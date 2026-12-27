//! Two-way joins of new road and pavement graphs to the city.
#[cfg(feature = "walk")]
mod preview;
use super::{Connection, Graph, TYPE_GRAPH, bad, graph_flags, roads};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::resource::graph::{distance, node_flags};
use crate::workspace::{ResourceKey, Workspace};
#[cfg(feature = "walk")]
pub(super) use preview::require_ground;
#[cfg(feature = "walk")]
pub use preview::{Options, Site, Support, scan};

/// Maximum number of joins edited as one district.
pub const MAX_LINKS: usize = 64;

pub(crate) fn validate(level: &str, connections: &[Connection]) -> Result<()> {
    if connections.len() > MAX_LINKS {
        return Err(bad(format!("choose at most {MAX_LINKS} city connections")));
    }
    for c in connections {
        if !c.point.into_iter().all(f32::is_finite) {
            return Err(bad("the connection point must be finite"));
        }
        let key: ResourceKey = c
            .graph
            .trim()
            .parse()
            .map_err(|e| bad(format!("invalid graph key: {e}")))?;
        if key.type_id != TYPE_GRAPH || !key.stream.starts_with(&format!("{level}/")) {
            return Err(bad(format!(
                "{key} must name a navigation graph in {level}"
            )));
        }
    }
    Ok(())
}

fn city_graphs<'a>(
    game: &'a GameInstance,
    index: &'a ResourceIndex,
    ws: &'a Workspace,
    level: &str,
) -> impl Iterator<Item = Result<(ResourceKey, usize, Graph)>> + 'a {
    let root = format!("{level}/");
    index
        .entries
        .iter()
        .filter(|e| e.header.type_id == TYPE_GRAPH)
        .filter_map(move |e| {
            let s = e.stream as usize;
            let name = game.streams()[s].stream_name();
            if !name.starts_with(&root) || game.is_staged(s) {
                return None;
            }
            Some(
                ws.current_data(game, s, e.resource as usize)
                    .and_then(|b| Ok((ResourceKey::new(&name, &e.header), s, Graph::parse(&b)?))),
            )
        })
}

fn verify_pair(a: &Graph, b: &Graph) -> Result<()> {
    let kind = graph_flags::VEHICULAR | graph_flags::PED;
    if a.flags & b.flags & kind == 0 {
        return Err(bad(format!("incompatible city graph {}", b.guid)));
    }
    let mut found = false;
    for (src, n) in a.nodes.iter().enumerate() {
        for edge in &n.neighbour_links {
            if a.neighbours.get(edge.neighbour as usize) != Some(&b.guid) {
                continue;
            }
            found = true;
            let dst = edge.node as usize;
            let target = b
                .nodes
                .get(dst)
                .ok_or_else(|| bad(format!("missing node {dst} in {}", b.guid)))?;
            if (n.flags | target.flags) & (node_flags::DISABLED | node_flags::BLOCKED) != 0 {
                return Err(bad(format!(
                    "blocked endpoint of city link {} #{src} to {} #{dst}",
                    a.guid, b.guid
                )));
            }
            let d = distance(n.position, target.position);
            let reverse = target.neighbour_links.iter().find(|r| {
                r.node as usize == src && b.neighbours.get(r.neighbour as usize) == Some(&a.guid)
            });
            let Some(reverse) = reverse else {
                return Err(bad(format!(
                    "missing return link from {} #{dst} to {} #{src}",
                    b.guid, a.guid
                )));
            };
            if !d.is_finite()
                || d > roads::MAX_CONNECTION
                || [edge.length, reverse.length]
                    .iter()
                    .any(|v| !v.is_finite() || (v - d).abs() > 0.05)
            {
                return Err(bad(format!(
                    "city link from {} #{src} to {} #{dst} has inconsistent length ({d:.1} m)",
                    a.guid, b.guid
                )));
            }
        }
    }
    if !found {
        return Err(bad(format!(
            "no city links between {} and {}",
            a.guid, b.guid
        )));
    }
    Ok(())
}

pub(super) struct Join {
    #[cfg(feature = "walk")]
    stream: Option<usize>,
    #[cfg(feature = "walk")]
    from: [f32; 3],
    to: [f32; 3],
    restricted: bool,
}

/// Check ordinary traffic separately from topology. The dock has a
/// completely connected graph, but its streets only permit chases.
fn restricted(graph: &Graph, at: usize) -> bool {
    use crate::resource::graph::{PropertyValue, road::link_props};
    if graph.flags & graph_flags::VEHICULAR == 0 {
        return false;
    }
    let open = |l: &crate::resource::graph::Link| {
        let Some(p) = l
            .properties
            .and_then(|i| graph.property_instances.get(i as usize))
        else {
            return true;
        };
        let Some(set) = graph.property_sets.get(p.set as usize) else {
            return false;
        };
        !set.fields.iter().zip(&p.values).any(|(f, v)| {
            f.name.0 == link_props::NO_TRAFFIC
                && matches!(v,PropertyValue::UInt(value) if *value!=0)
        })
    };
    !graph.nodes[at].links.iter().any(open)
        || !graph.links().any(|(_, l)| l.to as usize == at && open(l))
}

pub(super) fn traffic_warning(links: &[Join]) -> Option<String> {
    let [x, _, z] = links.iter().find(|l| l.restricted)?.to;
    Some(format!(
        "ordinary traffic has no two-way continuation on the local city streets at X {x:.1}, Z {z:.1}. Check street directions and NO_TRAFFIC. The city restrictions were left unchanged."
    ))
}

/// Re-read workspace bytes, including the other end, before committing.
pub(super) fn verify(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    level: &str,
    local: &Graph,
) -> Result<Vec<Join>> {
    let mut found = Vec::new();
    let mut pending = local.neighbours.clone();
    if pending.is_empty() {
        return Ok(found);
    }
    let root = format!("{level}/");
    let additions = ws
        .changes()
        .filter(|c| {
            c.is_added()
                && !c.removed
                && c.key.type_id == TYPE_GRAPH
                && c.key.stream.starts_with(&root)
                && local
                    .neighbours
                    .iter()
                    .any(|g| g.0 == crate::create::guid_bytes(&c.key.ids))
        })
        .map(|c| {
            let bytes = ws
                .data(&c.key)?
                .ok_or_else(|| bad(format!("missing {}", c.key)))?;
            Ok((None, Graph::parse(&bytes)?))
        });
    let originals = city_graphs(game, index, ws, level).map(|r| r.map(|(_, s, g)| (Some(s), g)));
    for candidate in additions.chain(originals) {
        let (_stream, other) = candidate?;
        if let Some(i) = pending.iter().position(|g| *g == other.guid) {
            verify_pair(local, &other)?;
            verify_pair(&other, local)?;
            for n in &local.nodes {
                for edge in &n.neighbour_links {
                    if local.neighbours.get(edge.neighbour as usize) == Some(&other.guid) {
                        let at = edge.node as usize;
                        found.push(Join {
                            #[cfg(feature = "walk")]
                            stream: _stream,
                            #[cfg(feature = "walk")]
                            from: n.position,
                            to: other.nodes[at].position,
                            restricted: restricted(&other, at),
                        });
                    }
                }
            }
            pending.swap_remove(i);
            if pending.is_empty() {
                return Ok(found);
            }
        }
    }
    Err(bad(format!(
        "cannot resolve city graph {} in {level}",
        pending[0]
    )))
}

/// Follow authored directions from every verified boundary crossing, then
/// follow the reversed graph to see which nodes can get back to the city.
/// An isolated walk or loop can be intentional, so these are advisory.
pub(super) fn coverage(graph: &Graph) -> String {
    let count = graph.nodes.len();
    let mut next = vec![Vec::new(); count];
    let mut prev = vec![Vec::new(); count];
    let mut gates = Vec::new();
    let enabled = |i: usize| {
        graph
            .nodes
            .get(i)
            .is_some_and(|n| n.flags & (node_flags::DISABLED | node_flags::BLOCKED) == 0)
    };
    for (i, n) in graph.nodes.iter().enumerate() {
        if !enabled(i) {
            continue;
        }
        if n.neighbour_links
            .iter()
            .any(|e| graph.neighbours.get(e.neighbour as usize).is_some())
        {
            gates.push(i);
        }
        for edge in &n.links {
            let j = edge.to as usize;
            if enabled(j) {
                next[i].push(j);
                prev[j].push(i);
            }
        }
    }
    let reachable = |edges: &[Vec<usize>]| {
        let mut visited = vec![false; count];
        let mut pending = gates.clone();
        while let Some(i) = pending.pop() {
            if !visited[i] {
                visited[i] = true;
                pending.extend_from_slice(&edges[i]);
            }
        }
        visited
    };
    let from = reachable(&next);
    let to = reachable(&prev);
    let mut text = format!(
        "{} of {count} local nodes have routes both ways",
        (0..count).filter(|&i| from[i] && to[i]).count()
    );
    for (problem, visited) in [("unreachable from city", from), ("no return to city", to)] {
        if let Some(i) = visited.iter().position(|v| !*v) {
            let [x, _, z] = graph.nodes[i].position;
            text.push_str(&format!(
                ". {problem}: {} (first #{i} at X {x:.1}, Z {z:.1})",
                visited.iter().filter(|v| !**v).count()
            ));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::simgroup::Guid;

    #[test]
    fn one_way_junction_reports_only_the_missing_direction() {
        let mut a = Graph::new(Guid([1; 16]), graph_flags::VEHICULAR);
        for x in [0., 10., 20.] {
            a.add_node([x, 0., 0.], 2.).unwrap();
        }
        a.add_neighbour_link(0, Guid([2; 16]), 0, [-10., 0., 0.], None)
            .unwrap();
        a.add_link(0, 1, 0).unwrap();
        a.add_link(1, 2, 0).unwrap();
        assert!(coverage(&a).contains("no return to city: 2"));
        assert!(!coverage(&a).contains("unreachable from city"));
        a.add_link(2, 0, 0).unwrap();
        assert!(coverage(&a).starts_with("3 of 3"));
        a.nodes[1].flags |= node_flags::BLOCKED;
        assert!(coverage(&a).contains("unreachable from city: 2"));
    }

    #[test]
    fn both_ends_must_agree_on_the_node_and_the_distance() {
        let mut a = Graph::new(Guid([1; 16]), graph_flags::VEHICULAR);
        let mut b = Graph::new(Guid([2; 16]), graph_flags::VEHICULAR);
        let x = [0., 0., 0.];
        let y = [10., 0., 0.];
        a.add_node(x, 2.).unwrap();
        b.add_node(y, 2.).unwrap();
        a.add_neighbour_link(0, b.guid, 0, y, None).unwrap();
        assert!(verify_pair(&a, &b).is_err());
        b.add_neighbour_link(0, a.guid, 0, x, None).unwrap();
        verify_pair(&a, &b).unwrap();
        let mut detached = a.clone();
        detached.nodes[0].neighbour_links.clear();
        assert!(verify_pair(&detached, &b).is_err());
        b.nodes[0].position[0] = 15.;
        assert!(verify_pair(&a, &b).is_err());
        b.nodes[0].position[0] = 10.;
        b.nodes[0].neighbour_links[0].node = 2;
        assert!(verify_pair(&a, &b).is_err());
    }
}
