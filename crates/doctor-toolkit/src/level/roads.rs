//! New roads for traffic: a vehicle graph in a stream, linked with the
//! graphs beside it ([`crate::resource::graph::road`]).

use std::collections::BTreeMap;

use super::navgraph::GraphRef;
use crate::container::ustream::ResourceHeader;
use crate::create::{self, IdForm, guid_bytes};
use crate::game::{GameInstance, ResourceIndex, StreamFile};
use crate::resource::graph::road::{Connection, RoadPlan};
use crate::resource::graph::{Graph, TYPE_GRAPH, distance, graph_flags};
use crate::resource::simgroup::Guid;
use crate::workspace::{NewResourceEdit, ResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result, identity, zone_ops};

/// Longest link into another graph. Those of the game are up to about 100 m;
/// a longer one is almost surely a wrong point or graph.
pub const MAX_CONNECTION: f32 = 120.0;

/// What [`add_roads`] recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct AddedRoads {
    pub key: ResourceKey,
    pub nodes: usize,
    pub links: usize,
    /// Every connection: node of the new graph, the other graph, its node
    /// and the distance.
    pub connections: Vec<(u16, ResourceKey, u16, f32)>,
    /// Every stream the operation changed, the one of the graph first.
    pub streams: Vec<String>,
}

fn bad(what: impl Into<String>) -> Error {
    Error::InvalidArgument(what.into())
}

/// Records the vehicle graph of `plan` as a new resource of `stream`, with
/// links both ways into the graphs of its connections: one undoable
/// operation. `game` is the game with the new streams of the workspace
/// ([`Workspace::stage`]).
pub fn add_roads(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    stream: &str,
    plan: &RoadPlan,
) -> Result<AddedRoads> {
    let stream = zone_ops::any_stream(game, ws, stream)?;
    let seed = identity::seed(
        ws,
        &format!("{stream}:roads:{:?}", plan.roads.first().map(|r| &r.points)),
    );
    let ids = ws
        .used_ids(index)
        .new_ids(IdForm::Guid, TYPE_GRAPH, &[0; 4], &seed);
    let mut graph = plan.build(Guid(guid_bytes(&ids)))?;

    let mut others: BTreeMap<(usize, usize), (ResourceKey, Graph)> = BTreeMap::new();
    let mut connections = Vec::new();
    for c in &plan.connect {
        connections.push(connect(game, ws, &mut graph, &mut others, c)?);
    }
    for g in std::iter::once(&graph).chain(others.values().map(|(_, g)| g)) {
        if let Some(problem) = g.problems().first() {
            return Err(bad(format!(
                "the graph {} cannot be used: {problem}",
                g.guid
            )));
        }
    }

    let mut edits: BTreeMap<usize, Vec<ResourceEdit>> = BTreeMap::new();
    for ((s, r), (_, g)) in &others {
        edits.entry(*s).or_default().push(ResourceEdit {
            index: *r,
            data: g.to_bytes()?,
            storage: StorageChoice::Keep,
        });
    }
    let edits: Vec<_> = edits.into_iter().collect();
    let defaults = create::type_defaults(TYPE_GRAPH);
    let header = ResourceHeader {
        mem_policy: defaults.mem_policy,
        alignment: defaults.alignment,
        type_id: TYPE_GRAPH,
        ids,
        data_size: 0,
    };
    let key = ResourceKey::new(&stream, &header);
    let mut streams = vec![stream.clone()];
    for (s, _) in &edits {
        let name = game.streams()[*s].stream_name();
        if !streams.contains(&name) {
            streams.push(name);
        }
    }
    let label = format!(
        "Add roads {key}: {} node(s), {} connection(s)",
        graph.nodes.len(),
        connections.len()
    );
    ws.change_resources(
        game,
        &label,
        &edits,
        &[NewResourceEdit {
            stream,
            header,
            data: graph.to_bytes()?,
            storage: StorageChoice::Raw,
            before: None,
        }],
    )?;
    Ok(AddedRoads {
        key,
        nodes: graph.nodes.len(),
        links: graph.link_count(),
        connections,
        streams,
    })
}

/// Links `graph` and the graph of `c` both ways. `others` keeps the graphs
/// changed so far.
fn connect(
    game: &GameInstance,
    ws: &Workspace,
    graph: &mut Graph,
    others: &mut BTreeMap<(usize, usize), (ResourceKey, Graph)>,
    c: &Connection,
) -> Result<(u16, ResourceKey, u16, f32)> {
    let (key, found) = open_graph(game, ws, &c.graph)?;
    if found.graph.flags & graph_flags::VEHICULAR == 0 {
        return Err(bad(format!(
            "{key} is not a vehicle graph: roads meet only graphs of cars"
        )));
    }
    let (_, other) = others
        .entry((found.stream, found.resource))
        .or_insert_with(|| (key.clone(), found.graph));
    let own = graph
        .nearest_node(c.point)
        .ok_or_else(|| bad("the new graph has no nodes"))?;
    let position = graph.nodes[own].position;
    let node = match c.node {
        Some(n) => n as usize,
        None => other
            .nearest_node(position)
            .ok_or_else(|| bad(format!("{key} has no nodes")))?,
    };
    let target = other
        .nodes
        .get(node)
        .ok_or_else(|| bad(format!("{key} has no node {node}")))?
        .position;
    let length = distance(position, target);
    if length > MAX_CONNECTION {
        return Err(bad(format!(
            "{length:.0} m from {position:?} to node {node} of {key}: a connection is at most \
             {MAX_CONNECTION:.0} m; bring the road closer or name another node"
        )));
    }
    graph.add_neighbour_link(own, other.guid, node as u16, target, None)?;
    other.add_neighbour_link(node, graph.guid, own as u16, position, None)?;
    Ok((own as u16, key, node as u16, length))
}

/// A graph by its key, with workspace edits.
pub fn open_graph(
    game: &GameInstance,
    ws: &Workspace,
    text: &str,
) -> Result<(ResourceKey, GraphRef)> {
    let key: ResourceKey = text
        .trim()
        .parse()
        .map_err(|e| bad(format!("`{text}` is not a resource key: {e}")))?;
    if key.type_id != TYPE_GRAPH {
        return Err(bad(format!("{key} is not a navigation graph")));
    }
    let stream = game
        .find_stream(&key.stream)
        .ok_or_else(|| bad(format!("no stream {}", key.stream)))?;
    let file = StreamFile::open(&game.streams()[stream].path)?;
    let resource = key
        .find_in(file.layout())
        .ok_or_else(|| bad(format!("{key} is not in its stream")))?;
    let graph = Graph::parse(&ws.current_data(game, stream, resource)?)?;
    Ok((
        key,
        GraphRef {
            stream,
            resource,
            graph,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn new_roads_meet_a_graph_of_the_game_both_ways() {
        let tmp = tempfile::tempdir().unwrap();
        testing::write_game(tmp.path()).unwrap();
        testing::write_extra_streams(tmp.path()).unwrap();
        let game = GameInstance::open(tmp.path()).unwrap();
        let (index, _) = game.build_index(|_| {});
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let nav = game.find_stream(testing::NAV).unwrap();
        let key = {
            let file = StreamFile::open(&game.streams()[nav].path).unwrap();
            ResourceKey::new(testing::NAV, &file.layout().resources[0].header)
        };
        let plan: RoadPlan = serde_json::from_value(serde_json::json!({
            "roads": [{ "points": [[60, 0, 0], [30, 0, 0]], "lanes": 2 }],
            "connect": [{ "point": [30, 0, 0], "graph": key.to_string() }],
        }))
        .unwrap();

        // The graph of the miniature game is a ground graph.
        let e = add_roads(&game, &index, &mut ws, testing::LEVEL, &plan).unwrap_err();
        assert!(e.to_string().contains("not a vehicle graph"), "{e}");
        let (_, mut old) = open_graph(&game, &ws, &key.to_string()).unwrap();
        old.graph.flags = graph_flags::VEHICULAR;
        super::super::navgraph::save_graph(&game, &mut ws, &old, None, "vehicles").unwrap();

        let added = add_roads(&game, &index, &mut ws, testing::LEVEL, &plan).unwrap();
        assert_eq!((added.nodes, added.links), (3, 4));
        assert_eq!(added.connections.len(), 1);
        let (own, _, node, length) = added.connections[0];
        assert_eq!((own, node, length), (1, 2, 10.0));
        assert_eq!(added.streams, [testing::LEVEL, testing::NAV]);
        let new = Graph::parse(&ws.data(&added.key).unwrap().unwrap()).unwrap();
        let (_, back) = open_graph(&game, &ws, &key.to_string()).unwrap();
        assert_eq!(new.guid.0, guid_bytes(&added.key.ids));
        assert_eq!(new.neighbours, [back.graph.guid]);
        assert_eq!(back.graph.neighbours, [new.guid]);
        assert_eq!(back.graph.nodes[2].neighbour_links[0].node, 1);

        // One undo takes both back.
        ws.undo().unwrap();
        assert!(ws.data(&added.key).unwrap().is_none());
        let (_, back) = open_graph(&game, &ws, &key.to_string()).unwrap();
        assert!(back.graph.neighbours.is_empty());
    }
}
