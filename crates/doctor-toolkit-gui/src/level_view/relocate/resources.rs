//! Read a stable workspace snapshot on a worker. Only complete, isolated
//! pedestrian graphs inside the selection are candidates for translation.
//! Incoming graph links are checked outside the selected streams too.
use super::{Area, Impact, retarget::Redirect};
use doctor_toolkit::{
    Error, Result,
    game::{GameInstance, ResourceIndex},
    import::file::FileTarget,
    level::refs,
    resource::{
        doc::cover::{self, CoverEdit},
        graph::{Graph, TYPE_GRAPH, graph_flags},
        points::{PointTable, TYPE_POINTS},
        simgroup::{Guid, SimGroup},
    },
    workspace::{ResourceKey, Workspace},
};
use doctor_toolkit_mods::i18n::tr;
use std::collections::HashSet;

pub(crate) struct Change {
    pub label: String,
    pub included: bool,
    target: FileTarget,
    before: Vec<u8>,
    after: Payload,
}

enum Payload {
    Data(Vec<u8>),
    Redirect { from: Guid, to: Guid, count: usize },
}

impl Change {
    pub(super) fn redirect(
        target: FileTarget,
        before: Vec<u8>,
        from: Guid,
        to: Guid,
        count: usize,
    ) -> Self {
        Self {
            label: tr("relocate.replace").to_owned(),
            included: true,
            target,
            before,
            after: Payload::Redirect { from, to, count },
        }
    }

    pub fn record(self, game: &GameInstance, ws: &mut Workspace) -> Result<()> {
        if self.target.current(game, ws)? != self.before {
            return Err(Error::InvalidArgument(tr("relocate.changed").into()));
        }
        let data = match self.after {
            Payload::Data(data) => data,
            Payload::Redirect { from, to, count } => {
                let mut group = SimGroup::parse(&self.before)?;
                refs::retarget(&mut group, from, to, count)?
            }
        };
        self.target.record(game, ws, data, &self.label)
    }
}

#[derive(Default)]
pub(crate) struct Scan {
    pub references: Vec<refs::Reference>,
    pub changes: Vec<Change>,
    pub fixed: usize,
    pub(super) redirect: Option<Redirect>,
}

fn targets(game: &GameInstance, index: &ResourceIndex, ws: &Workspace) -> Vec<FileTarget> {
    let mut list = Vec::new();
    for e in &index.entries {
        if !matches!(e.header.type_id, TYPE_GRAPH | TYPE_POINTS) {
            continue;
        }
        let stream = e.stream as usize;
        let key = ResourceKey::new(&game.streams()[stream].stream_name(), &e.header);
        if ws.change(&key).is_some_and(|c| c.removed || c.is_added()) {
            continue;
        }
        list.push(FileTarget::Game {
            stream,
            resource: e.resource as usize,
            key,
        });
    }
    list.extend(
        ws.changes()
            .filter(|c| {
                c.is_added() && !c.removed && matches!(c.key.type_id, TYPE_GRAPH | TYPE_POINTS)
            })
            .map(|c| FileTarget::Added(c.key.clone())),
    );
    list
}

fn within(areas: &[Area], stream: &str, p: [f32; 3]) -> bool {
    areas.iter().any(|a| a.stream == stream && a.near(p))
}

fn translated(p: [f32; 3], d: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| p[i] + d[i])
}

fn movable(graph: &Graph) -> bool {
    graph.flags & graph_flags::PED != 0
        && graph.flags & graph_flags::VEHICULAR == 0
        && graph.neighbours.is_empty()
        && graph.external_neighbours.is_empty()
        && graph.nodes.iter().all(|n| n.neighbour_links.is_empty())
}

impl Scan {
    pub(crate) fn read(
        game: &GameInstance,
        index: &ResourceIndex,
        ws: &Workspace,
        impact: &Impact,
    ) -> Result<Self> {
        let mut out = Self {
            references: refs::references_to(game, ws, &impact.guids)?,
            ..Default::default()
        };
        if let Some((location, object)) = impact.single
            && !out.references.is_empty()
            && impact.guids.len() == 1
        {
            out.redirect = Redirect::read(
                game,
                ws,
                location,
                object,
                *impact.guids.iter().next().unwrap(),
                &out.references,
            )?;
        }
        // The scene can still be uploading, or the editor can be running
        // without GPU geometry. Decode the actual source on the worker.
        let mut areas = impact.areas.clone();
        for (stream, pieces, frame) in &impact.unread {
            let mut bounds = super::math::Aabb::EMPTY;
            for piece in pieces {
                let mesh = impact.source.mesh(piece.mesh)?;
                let world = super::scene::flatten(&super::compose(&piece.matrix, frame));
                bounds.union(
                    &super::math::Aabb {
                        min: mesh.aabb_min,
                        max: mesh.aabb_max,
                    }
                    .transformed(&world),
                );
            }
            if !bounds.is_empty() {
                areas.push(Area {
                    stream: stream.clone(),
                    bounds,
                });
            }
        }
        let mut possible = Vec::new();
        let mut incoming = HashSet::new();
        let mut unknown = false;
        for target in targets(game, index, ws) {
            doctor_toolkit::work::check()?;
            let key = target.key();
            let local = areas.iter().any(|a| a.stream == key.stream);
            if !local && key.type_id == TYPE_POINTS {
                continue;
            }
            let data = target.current(game, ws)?;
            if key.type_id == TYPE_GRAPH {
                let Ok(graph) = Graph::parse(&data) else {
                    if local {
                        out.fixed += 1;
                    }
                    unknown = true;
                    continue;
                };
                incoming.extend(graph.neighbours.iter().copied());
                if !local {
                    continue;
                }
                let inside = graph
                    .nodes
                    .iter()
                    .filter(|n| within(&areas, &key.stream, n.position))
                    .count();
                if inside == 0 {
                    continue;
                }
                if inside == graph.nodes.len() && movable(&graph) && impact.delta.is_some() {
                    possible.push((target, data, graph));
                } else {
                    out.fixed += 1;
                }
            } else {
                let table = PointTable::parse(&data)?;
                let edits: Vec<_> = table
                    .points
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| within(&areas, &key.stream, p.position))
                    .map(|(point, p)| CoverEdit::Set {
                        point,
                        position: impact.delta.map(|d| translated(p.position, d)),
                        heading: None,
                        kind: None,
                    })
                    .collect();
                if edits.is_empty() {
                    continue;
                }
                if impact.delta.is_none() {
                    out.fixed += 1;
                    continue;
                }
                let after = cover::edit(&data, &edits)?;
                out.changes.push(Change {
                    label: format!(
                        "{} × {} · {}",
                        tr("relocate.cover"),
                        edits.len(),
                        key.stream
                    ),
                    included: false,
                    target,
                    before: data,
                    after: Payload::Data(after),
                });
            }
        }
        for (target, data, mut graph) in possible {
            if unknown || incoming.contains(&graph.guid) {
                out.fixed += 1;
                continue;
            }
            let Some(d) = impact.delta else { continue };
            for node in &mut graph.nodes {
                node.position = translated(node.position, d);
            }
            graph.rebuild_rtree();
            let after = graph.to_bytes()?;
            Graph::parse(&after)?;
            out.changes.push(Change {
                label: format!(
                    "{} × {} · {} · {}",
                    tr("relocate.route"),
                    graph.nodes.len(),
                    target.key().stream,
                    graph.guid
                ),
                included: false,
                target,
                before: data,
                after: Payload::Data(after),
            });
        }
        Ok(out)
    }
}
