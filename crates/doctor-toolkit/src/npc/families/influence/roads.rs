//! Optional road context for the point map. These are links in the
//! vehicle navigation graphs, not claims about exact pavement boundaries.
use super::CITIES;
use crate::{
    game::{GameInstance, ResourceIndex},
    resource::{
        graph::{Graph, TYPE_GRAPH, graph_flags},
        simgroup::Guid,
    },
    workspace::{ResourceKey, Workspace},
};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Default)]
pub struct Roads {
    pub segments: Vec<[[f32; 2]; 2]>,
    pub skipped: usize,
}

#[derive(Default)]
struct Network {
    graphs: BTreeMap<[u8; 16], Graph>,
    ambiguous: HashSet<Guid>,
    skipped: usize,
}

impl Network {
    fn push(&mut self, data: crate::Result<Vec<u8>>) {
        let Ok(bytes) = data else {
            self.skipped += 1;
            return;
        };
        // Graph flags at 0x4e are little-endian. Avoid parsing thousands
        // of unrelated patrol, pedestrian and visibility graphs.
        if bytes
            .get(0x4e)
            .is_some_and(|&v| u16::from(v) & graph_flags::VEHICULAR == 0)
        {
            return;
        }
        let Ok(graph) = Graph::parse(&bytes) else {
            self.skipped += 1;
            return;
        };
        let id = graph.guid;
        if self.ambiguous.contains(&id) {
            return;
        }
        if let Some(first) = self.graphs.get(&id.0) {
            if *first != graph {
                self.graphs.remove(&id.0);
                self.ambiguous.insert(id);
                self.skipped += 1;
            }
        } else {
            self.graphs.insert(id.0, graph);
        }
    }

    fn project(self) -> Roads {
        let mut out = Roads {
            skipped: self.skipped,
            ..Default::default()
        };
        let mut seen = HashSet::new();
        for graph in self.graphs.values() {
            for node in &graph.nodes {
                let [x, _, z] = node.position;
                let local = node.links.iter().map(|l| graph.nodes.get(l.to as usize));
                let remote = node.neighbour_links.iter().map(|l| {
                    let id = graph.neighbours.get(l.neighbour as usize)?;
                    self.graphs.get(&id.0)?.nodes.get(l.node as usize)
                });
                for other in local.chain(remote) {
                    let Some(other) = other else {
                        out.skipped += 1;
                        continue;
                    };
                    let [u, _, v] = other.position;
                    if ![x, z, u, v].iter().all(|n| n.is_finite()) {
                        out.skipped += 1;
                        continue;
                    }
                    let a = [x.to_bits(), z.to_bits()];
                    let b = [u.to_bits(), v.to_bits()];
                    if a != b && seen.insert([a.min(b), a.max(b)]) {
                        out.segments.push([[x, z], [u, v]]);
                    }
                }
            }
        }
        out
    }
}

pub fn read(game: &GameInstance, index: &ResourceIndex, ws: &Workspace) -> [Roads; 3] {
    let mut city: [Network; 3] = Default::default();
    let locate = |s: &str| {
        CITIES.iter().position(|name| {
            s == *name
                || s.strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    };
    let mut seen = HashSet::new();
    for entry in index
        .entries
        .iter()
        .filter(|e| e.header.type_id == TYPE_GRAPH)
    {
        let stream = entry.stream as usize;
        let Some(info) = game.streams().get(stream) else {
            continue;
        };
        let name = info.stream_name();
        let Some(i) = locate(&name) else { continue };
        let key = ResourceKey::new(&name, &entry.header);
        if ws.change(&key).is_some_and(|c| c.removed) || !seen.insert(key) {
            continue;
        }
        city[i].push(ws.current_data(game, stream, entry.resource as usize));
    }
    for change in ws
        .changes()
        .filter(|c| c.is_added() && !c.removed && c.key.type_id == TYPE_GRAPH)
    {
        if let Some(i) = locate(&change.key.stream)
            && !seen.contains(&change.key)
        {
            city[i].push(ws.store().get(&change.payload));
        }
    }
    city.map(Network::project)
}

#[test]
fn a_missing_road_graph_leaves_the_point_map_available() {
    let mut broken = Network::default();
    broken.push(Ok(vec![]));
    let out = broken.project();
    assert!(out.segments.is_empty());
    assert_eq!(out.skipped, 1);
}
