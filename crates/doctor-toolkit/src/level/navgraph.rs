//! Navigation graphs (`graph`) of a level and their edits through the
//! workspace.
//!
//! A level shows the graphs of its chosen streams. Removing a node renumbers
//! the nodes after it, and other graphs may link into them (neighbour
//! links); [`save_graph`] follows the renumbering in every graph of the game
//! that names the edited one, so the links keep pointing at the same places.

use std::collections::{BTreeSet, HashMap};

use crate::game::{GameInstance, StreamFile};
use crate::resource::graph::{Graph, TYPE_GRAPH};
use crate::resource::simgroup::Guid;
use crate::workspace::{ResourceEdit, StorageChoice, Workspace};
use crate::{Error, Result};

/// A graph of the game as the workspace has it.
#[derive(Debug, Clone)]
pub struct GraphRef {
    pub stream: usize,
    pub resource: usize,
    pub graph: Graph,
}

/// The graphs of some streams (with workspace edits). Graphs that do not
/// parse are skipped and reported in the second list.
pub fn graphs_of_streams(
    game: &GameInstance,
    ws: Option<&Workspace>,
    streams: &[usize],
) -> Result<(Vec<GraphRef>, Vec<String>)> {
    let mut out = Vec::new();
    let mut failed = Vec::new();
    for &s in streams {
        let Some(info) = game.streams().get(s) else {
            continue;
        };
        let file = StreamFile::open(&info.path)?;
        for (r, res) in file.layout().resources.iter().enumerate() {
            if res.header.type_id != TYPE_GRAPH {
                continue;
            }
            let data = match ws {
                Some(ws) => ws.current_data(game, s, r)?,
                None => file.resource_data(r)?,
            };
            match Graph::parse(&data) {
                Ok(graph) => out.push(GraphRef {
                    stream: s,
                    resource: r,
                    graph,
                }),
                Err(e) => failed.push(format!("{} #{r}: {e}", info.rel_path)),
            }
        }
    }
    Ok((out, failed))
}

/// Every graph of the game that has a neighbour slot for `guid`.
pub fn graphs_linking_into(
    game: &GameInstance,
    ws: &Workspace,
    guid: Guid,
) -> Result<Vec<GraphRef>> {
    let all: Vec<usize> = (0..game.streams().len()).collect();
    let (graphs, _) = graphs_of_streams(game, Some(ws), &all)?;
    Ok(graphs
        .into_iter()
        .filter(|g| g.graph.neighbours.contains(&guid))
        .collect())
}

/// What [`save_graph`] recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedGraph {
    /// Neighbour links of other graphs that followed the renumbering.
    pub links: usize,
    /// Every stream the operation changed, the one of the graph first: a
    /// direct write into the game takes them all, or the graphs disagree.
    pub streams: Vec<String>,
}

/// Records an edited graph in the workspace. With `renumbered` (the map
/// [`Graph::remove_node`] returns), neighbour links of other graphs into
/// it follow. All graphs are one undoable operation: an error records
/// nothing, and one undo takes everything back.
pub fn save_graph(
    game: &GameInstance,
    ws: &mut Workspace,
    edited: &GraphRef,
    renumbered: Option<&[Option<u16>]>,
    label: &str,
) -> Result<SavedGraph> {
    let edit = |g: &GraphRef| -> Result<ResourceEdit> {
        Ok(ResourceEdit {
            index: g.resource,
            data: g.graph.to_bytes()?,
            storage: StorageChoice::Keep,
        })
    };
    let mut saved = SavedGraph::default();
    let mut edits: Vec<(usize, Vec<ResourceEdit>)> = vec![(edited.stream, vec![edit(edited)?])];
    // A map that keeps every number changes nothing elsewhere.
    let renumbered =
        renumbered.filter(|map| (0..).zip(map.iter()).any(|(old, new)| *new != Some(old)));
    if let Some(map) = renumbered {
        for mut other in graphs_linking_into(game, ws, edited.graph.guid)? {
            if (other.stream, other.resource) == (edited.stream, edited.resource) {
                continue;
            }
            let n = other.graph.remap_links_into(edited.graph.guid, map);
            if n == 0 {
                continue;
            }
            saved.links += n;
            match edits.iter_mut().find(|(s, _)| *s == other.stream) {
                Some((_, list)) => list.push(edit(&other)?),
                None => edits.push((other.stream, vec![edit(&other)?])),
            }
        }
    }
    saved.streams = edits
        .iter()
        .map(|(s, _)| game.streams()[*s].stream_name())
        .collect();
    ws.change_resources(game, label, &edits, &[])?;
    Ok(saved)
}

/// The new number of every node of `old` in `new`, a graph read from a file,
/// or what is missing to know it. `linked` are the nodes of `old` other
/// graphs link to: only their numbers must be known.
///
/// A node with the position of exactly one old node is that node. What is
/// left keeps its number when both graphs have the same number of nodes (the
/// node was moved); otherwise it was removed or moved, and the file does not
/// say which.
pub fn match_nodes(
    old: &Graph,
    new: &Graph,
    linked: &BTreeSet<u16>,
) -> std::result::Result<Vec<Option<u16>>, Vec<u16>> {
    let bits = |p: [f32; 3]| p.map(f32::to_bits);
    let mut at_old: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
    for (i, n) in old.nodes.iter().enumerate() {
        at_old.entry(bits(n.position)).or_default().push(i);
    }
    let mut at_new: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
    for (i, n) in new.nodes.iter().enumerate() {
        at_new.entry(bits(n.position)).or_default().push(i);
    }
    let same_count = old.nodes.len() == new.nodes.len();
    let mut map: Vec<Option<u16>> = vec![None; old.nodes.len()];
    let mut unknown: Vec<usize> = Vec::new();
    let mut taken = vec![false; new.nodes.len()];
    for (i, n) in old.nodes.iter().enumerate() {
        let here = &at_old[&bits(n.position)];
        match at_new.get(&bits(n.position)) {
            // Several nodes at one place, as many as before: in their order.
            Some(there) if there.len() == here.len() => {
                let rank = here.iter().position(|&k| k == i).expect("listed above");
                map[i] = Some(there[rank] as u16);
                taken[there[rank]] = true;
            }
            _ => unknown.push(i),
        }
    }
    let mut missing = Vec::new();
    for i in unknown {
        if same_count && !taken[i] {
            map[i] = Some(i as u16);
        } else if linked.contains(&(i as u16)) {
            missing.push(i as u16);
        }
    }
    if missing.is_empty() {
        Ok(map)
    } else {
        Err(missing)
    }
}

/// Records a graph read from a file in place of `edited.graph`. Links of
/// other graphs into it follow the nodes: by `renumbered` (the new number of
/// every old node, `None` for a removed one), or by the positions of the
/// nodes ([`match_nodes`]). When neither tells where a node other graphs
/// link to went, the import is refused.
pub fn import_graph(
    game: &GameInstance,
    ws: &mut Workspace,
    old: &GraphRef,
    new: Graph,
    renumbered: Option<&[Option<u16>]>,
    label: &str,
) -> Result<SavedGraph> {
    let bad = |text: String| Err(Error::InvalidArgument(text));
    let mut linked: BTreeSet<u16> = BTreeSet::new();
    for other in graphs_linking_into(game, ws, old.graph.guid)? {
        if (other.stream, other.resource) == (old.stream, old.resource) {
            continue;
        }
        let slots: Vec<usize> = (0..other.graph.neighbours.len())
            .filter(|&s| other.graph.neighbours[s] == old.graph.guid)
            .collect();
        for l in other.graph.nodes.iter().flat_map(|n| &n.neighbour_links) {
            if slots.contains(&(l.neighbour as usize)) {
                linked.insert(l.node);
            }
        }
    }
    let map = match renumbered {
        Some(map) => {
            if map.len() != old.graph.nodes.len() {
                return bad(format!(
                    "the renumbering names {} node(s), the graph has {}",
                    map.len(),
                    old.graph.nodes.len()
                ));
            }
            if let Some(n) = map
                .iter()
                .flatten()
                .find(|&&n| n as usize >= new.nodes.len())
            {
                return bad(format!(
                    "the renumbering names node {n}, the file has {} node(s)",
                    new.nodes.len()
                ));
            }
            map.to_vec()
        }
        None => match match_nodes(&old.graph, &new, &linked) {
            Ok(map) => map,
            Err(missing) => {
                let list: Vec<String> = missing.iter().map(u16::to_string).collect();
                return bad(format!(
                    "neighbour graphs link to node(s) {} of this graph, and the file does not say \
                     where they went: no node has their position, and the number of nodes is \
                     another one. Say it with `graph-import --renumber OLD:NEW,…` (`OLD:-` for a \
                     removed node), or remove nodes one by one with `graph-edit --remove-node`",
                    list.join(", ")
                ));
            }
        },
    };
    let edited = GraphRef {
        stream: old.stream,
        resource: old.resource,
        graph: new,
    };
    save_graph(game, ws, &edited, Some(&map), label)
}
