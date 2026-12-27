//! Two-way joins of new road and pavement graphs to the city.
#[cfg(feature = "walk")]
mod preview;
use super::{Connection, Graph, TYPE_GRAPH, bad, graph_flags, roads};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::resource::graph::distance;
use crate::workspace::{ResourceKey, Workspace};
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

/// Re-read workspace bytes, including the other end, before committing.
pub(super) fn verify(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    level: &str,
    local: &Graph,
) -> Result<usize> {
    let mut pending = local.neighbours.clone();
    if pending.is_empty() {
        return Ok(0);
    }
    for candidate in city_graphs(game, index, ws, level) {
        let (_, _, other) = candidate?;
        if let Some(i) = pending.iter().position(|g| *g == other.guid) {
            verify_pair(local, &other)?;
            verify_pair(&other, local)?;
            pending.swap_remove(i);
            if pending.is_empty() {
                return Ok(local.neighbour_link_count());
            }
        }
    }
    Err(bad(format!(
        "cannot resolve city graph {} in {level}",
        pending[0]
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::simgroup::Guid;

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
