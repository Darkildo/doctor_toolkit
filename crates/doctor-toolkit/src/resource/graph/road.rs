//! Roads for traffic: a vehicle graph built from the lines of its roads, and
//! the properties of links that traffic reads.
//!
//! The game keeps the roads of a zone in a graph of type
//! [`graph_flags::VEHICULAR`]: nodes along the middle of the road, a link in
//! each direction of travel, and optional properties of the links. What a
//! property means is read from the code of the game (addresses at the
//! constants); their names are not known, only the hashes.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::derive::distance;
use super::{
    Graph, NeighbourLink, PropertyField, PropertyInstance, PropertyKind, PropertySet,
    PropertyValue, graph_flags,
};
use crate::resource::simgroup::{Guid, Hash32};
use crate::{Error, Result};

/// Properties of the links of a vehicle graph, by hash.
pub mod link_props {
    /// Lanes in the direction of the link less one: 0, 1, 2 (`0x008628E0`).
    pub const LANES: u32 = 0xCD77_CA3A;
    /// Speed of the cars in m/s; 0: the default of the lanes (`0x008658D0`).
    pub const SPEED: u32 = 0xFDE0_BE51;
    /// Not 0: ordinary traffic does not drive here (`0x00863620`).
    pub const NO_TRAFFIC: u32 = 0xC2E4_3267;
    /// Not 0: chasing cars do not drive here (`0x00863620`).
    pub const NO_CHASE: u32 = 0xF727_6BE5;
    /// Bit 0: no car appears on the link (`0x0083BE80`).
    pub const NO_SPAWN: u32 = 0x5B25_C73B;
    /// Bit 2: a manager with flag 1 uses only such links (`0x0083BE80`).
    pub const MARKED: u32 = 0xEE65_4334;
}

/// Lanes the game knows in one direction.
pub const MAX_LANES: u8 = 3;

/// How cars use a link.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoadKind {
    /// Lanes in each direction, 1 to 3.
    pub lanes: u8,
    /// Speed of the cars in m/s; 0: 6.7, 11.2 or 20.1 m/s by the lanes.
    pub speed: f32,
    /// Ordinary traffic does not drive here, only chasing cars.
    pub no_traffic: bool,
    /// Chasing cars do not drive here.
    pub no_chase: bool,
    /// Cars drive here but none appears here.
    pub no_spawn: bool,
}

impl Default for RoadKind {
    fn default() -> Self {
        Self {
            lanes: 1,
            speed: 0.0,
            no_traffic: false,
            no_chase: false,
            no_spawn: false,
        }
    }
}

/// One road: a line of points in the order of travel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Road {
    /// Points on the middle of the road, `[x, y, z]`, on the ground.
    pub points: Vec<[f32; 3]>,
    /// The last point is joined with the first one.
    #[serde(default)]
    pub closed: bool,
    /// Cars drive only from the first point to the last.
    #[serde(default)]
    pub one_way: bool,
    /// As [`RoadKind::lanes`].
    #[serde(default = "one_lane")]
    pub lanes: u8,
    /// As [`RoadKind::speed`].
    #[serde(default)]
    pub speed: f32,
    /// As [`RoadKind::no_traffic`].
    #[serde(default)]
    pub no_traffic: bool,
    /// As [`RoadKind::no_chase`].
    #[serde(default)]
    pub no_chase: bool,
    /// As [`RoadKind::no_spawn`].
    #[serde(default)]
    pub no_spawn: bool,
}

fn one_lane() -> u8 {
    1
}

impl Road {
    /// A two-way road of one lane each way through `points`.
    pub fn new(points: Vec<[f32; 3]>) -> Self {
        Self {
            points,
            closed: false,
            one_way: false,
            lanes: 1,
            speed: 0.0,
            no_traffic: false,
            no_chase: false,
            no_spawn: false,
        }
    }

    pub fn kind(&self) -> RoadKind {
        RoadKind {
            lanes: self.lanes,
            speed: self.speed,
            no_traffic: self.no_traffic,
            no_chase: self.no_chase,
            no_spawn: self.no_spawn,
        }
    }
}

/// The roads of a new graph. Points of different roads closer than `merge`
/// are one node: that is how roads meet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoadPlan {
    #[serde(default)]
    pub roads: Vec<Road>,
    /// Places where parked cars may stand: a graph of its own for each, as
    /// in the game.
    #[serde(default)]
    pub parking: Vec<ParkingPlace>,
    /// Longest link; longer stretches get nodes between. The links of the
    /// game are 5 to 30 m long (median 14 m).
    #[serde(default = "default_spacing")]
    pub spacing: f32,
    /// Points this close are the same node.
    #[serde(default = "default_merge")]
    pub merge: f32,
    /// Where the roads meet vehicle graphs of the game or of the mod; read
    /// by [`crate::level::roads::add_roads`].
    #[serde(default)]
    pub connect: Vec<Connection>,
}

/// A place for a parked car.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ParkingPlace {
    /// The point of the ground under the middle of the car, `[x, y, z]`.
    pub position: [f32; 3],
    /// Where its front looks, degrees: 0 is +Z, 90 is +X.
    #[serde(default)]
    pub heading: f32,
}

/// The parking graphs of the game: two nodes, the link between them (one
/// way) is the direction of the car (`0x0083AAC0`).
mod parked {
    /// Length of the link, metres.
    pub const LENGTH: f32 = 0.77;
    /// Height of the nodes above the ground.
    pub const LIFT: f32 = 0.25;
    pub const RADIUS: f32 = 0.12;
}

impl ParkingPlace {
    /// Its graph.
    pub fn build(&self, guid: Guid) -> Result<Graph> {
        if !self.heading.is_finite() {
            return Err(bad("the heading of a parking place is not a number"));
        }
        let [x, y, z] = self.position;
        let (sin, cos) = self.heading.to_radians().sin_cos();
        let half = parked::LENGTH / 2.0;
        let mut graph = Graph::new(guid, graph_flags::VEHICULAR_PARKING);
        graph.precomputed_paths = None;
        for side in [-half, half] {
            let k = push_node(
                &mut graph,
                [x + sin * side, y + parked::LIFT, z + cos * side],
            )?;
            graph.nodes[k as usize].radius = parked::RADIUS;
        }
        join(&mut graph, 0, 1, None)?;
        graph.rebuild_rtree();
        graph.precomputed_paths = super::compute_paths(&graph);
        Ok(graph)
    }
}

/// A link, both ways, between a point of the new roads and a node of
/// another vehicle graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Connection {
    /// The nearest node of the new roads.
    pub point: [f32; 3],
    /// The other graph, as a resource key (`gf2/…:graph:…`).
    pub graph: String,
    /// Its node; the one nearest to `point` when absent.
    #[serde(default)]
    pub node: Option<u16>,
}

fn default_spacing() -> f32 {
    20.0
}

fn default_merge() -> f32 {
    1.0
}

/// Radius of the nodes: that of 94% of the vehicle nodes of the game.
const NODE_RADIUS: f32 = 0.5;

fn bad(what: impl Into<String>) -> Error {
    Error::InvalidArgument(what.into())
}

impl RoadKind {
    fn check(&self) -> Result<()> {
        if !(1..=MAX_LANES).contains(&self.lanes) {
            return Err(bad(format!(
                "a road has 1 to {MAX_LANES} lanes in each direction, not {}",
                self.lanes
            )));
        }
        if !self.speed.is_finite() || self.speed < 0.0 {
            return Err(bad(
                "the speed of a road must be a non-negative number of m/s",
            ));
        }
        Ok(())
    }

    /// The values of the property set, in field order (sorted by hash).
    fn values(&self) -> [(u32, PropertyValue); 6] {
        let flag = |on: bool| PropertyValue::UInt(u32::from(on));
        [
            (link_props::NO_SPAWN, flag(self.no_spawn)),
            (link_props::NO_TRAFFIC, flag(self.no_traffic)),
            (
                link_props::LANES,
                PropertyValue::UInt(u32::from(self.lanes) - 1),
            ),
            (link_props::MARKED, PropertyValue::UInt(0)),
            (link_props::NO_CHASE, flag(self.no_chase)),
            (link_props::SPEED, PropertyValue::Float(self.speed)),
        ]
    }
}

impl Graph {
    /// The property instance for links of this kind, made when the graph
    /// has none; `None` for a plain road, which needs no properties.
    pub fn road_properties(&mut self, kind: RoadKind) -> Result<Option<u16>> {
        kind.check()?;
        if kind == RoadKind::default() {
            return Ok(None);
        }
        let values = kind.values();
        // The set of the game's own vehicle graphs, with its offsets.
        const OFFSETS: [u16; 6] = [0, 4, 16, 12, 8, 20];
        let set = PropertySet {
            fields: values
                .iter()
                .zip(OFFSETS)
                .map(|((name, value), offset)| PropertyField {
                    name: Hash32(*name),
                    kind: value.kind(),
                    offset,
                })
                .collect(),
        };
        debug_assert!(values[5].1.kind() == PropertyKind::Float);
        let set = match self.property_sets.iter().position(|s| *s == set) {
            Some(k) => k,
            None => {
                self.property_sets.push(set);
                self.property_sets.len() - 1
            }
        };
        let instance = PropertyInstance {
            set: u16::try_from(set).map_err(|_| bad("the graph has too many property sets"))?,
            values: values.iter().map(|(_, v)| *v).collect(),
        };
        let index = match self.property_instances.iter().position(|i| *i == instance) {
            Some(k) => k,
            None => {
                self.property_instances.push(instance);
                self.property_instances.len() - 1
            }
        };
        if index >= super::NO_PROPERTIES as usize {
            return Err(bad("the graph has too many property instances"));
        }
        Ok(Some(index as u16))
    }

    /// Adds a link from node `from` into node `node` of the graph `target`,
    /// which stands at `position`.
    pub fn add_neighbour_link(
        &mut self,
        from: usize,
        target: Guid,
        node: u16,
        position: [f32; 3],
        properties: Option<u16>,
    ) -> Result<()> {
        if target == self.guid {
            return Err(bad("a graph has no neighbour links into itself"));
        }
        let Some(own) = self.nodes.get(from) else {
            return Err(bad(format!("node {from} does not exist")));
        };
        let length = distance(own.position, position);
        let slot = match self.neighbours.iter().position(|g| *g == target) {
            Some(slot) => slot,
            None => {
                // Hash slots follow the GUID slots.
                let slot = self.neighbours.len();
                self.neighbours.push(target);
                for n in &mut self.nodes {
                    for l in &mut n.neighbour_links {
                        if l.neighbour as usize >= slot {
                            l.neighbour += 1;
                        }
                    }
                }
                slot
            }
        };
        let external = self.neighbours.len();
        let links = &mut self.nodes[from].neighbour_links;
        if links
            .iter()
            .any(|l| l.neighbour as usize == slot && l.node == node)
        {
            return Err(bad(format!(
                "node {from} is already linked with node {node} of that graph"
            )));
        }
        let at = links
            .iter()
            .position(|l| l.neighbour as usize >= external)
            .unwrap_or(links.len());
        if links.len() >= super::MAX_LINKS {
            return Err(bad(format!("node {from} has 255 links into other graphs")));
        }
        links.insert(
            at,
            NeighbourLink {
                neighbour: slot as u16,
                node,
                length,
                flags: 0,
                properties,
            },
        );
        Ok(())
    }
}

impl RoadPlan {
    /// A plan of these roads with the usual distances and no connections.
    pub fn of(roads: Vec<Road>) -> Self {
        Self {
            roads,
            spacing: default_spacing(),
            merge: default_merge(),
            connect: Vec::new(),
            parking: Vec::new(),
        }
    }

    /// The vehicle graph of the roads.
    pub fn build(&self, guid: Guid) -> Result<Graph> {
        if self.roads.is_empty() {
            return Err(bad("the plan has no roads"));
        }
        if !self.spacing.is_finite() || self.spacing < 2.0 {
            return Err(bad("`spacing` must be 2 m or more"));
        }
        if !self.merge.is_finite() || self.merge < 0.0 || self.merge >= self.spacing {
            return Err(bad("`merge` must be from 0 to less than `spacing`"));
        }
        let mut graph = Graph::new(guid, graph_flags::VEHICULAR);
        // Paths and the R-tree are built once, at the end.
        graph.precomputed_paths = None;
        // The points given first: roads meet at them, not at the nodes
        // between them.
        let mut lines = Vec::new();
        for (r, road) in self.roads.iter().enumerate() {
            let named = |e: Error| bad(format!("road {r}: {e}"));
            road.kind().check().map_err(named)?;
            let mut line: Vec<u16> = Vec::new();
            for p in &road.points {
                let k = self.node_at(&mut graph, *p).map_err(named)?;
                if line.last() != Some(&k) {
                    line.push(k);
                }
            }
            if road.closed && line.first() != line.last() {
                line.push(line[0]);
            }
            if line.len() < 2 {
                return Err(bad(format!("road {r} needs two points apart or more")));
            }
            lines.push(line);
        }
        let mut linked: BTreeSet<(u16, u16)> = BTreeSet::new();
        for (r, (road, line)) in self.roads.iter().zip(&lines).enumerate() {
            let properties = graph.road_properties(road.kind())?;
            for pair in line.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if linked.contains(&(a, b)) || (!road.one_way && linked.contains(&(b, a))) {
                    return Err(bad(format!(
                        "road {r}: a road between {:?} and {:?} exists",
                        graph.nodes[a as usize].position, graph.nodes[b as usize].position
                    )));
                }
                linked.insert((a, b));
                if !road.one_way {
                    linked.insert((b, a));
                }
                let (from, to) = (
                    graph.nodes[a as usize].position,
                    graph.nodes[b as usize].position,
                );
                let parts = (distance(from, to) / self.spacing).ceil().max(1.0) as usize;
                let mut last = a;
                for i in 1..=parts {
                    let next = if i == parts {
                        b
                    } else {
                        let t = i as f32 / parts as f32;
                        let p = std::array::from_fn(|c| from[c] + (to[c] - from[c]) * t);
                        push_node(&mut graph, p)?
                    };
                    join(&mut graph, last, next, properties)?;
                    if !road.one_way {
                        join(&mut graph, next, last, properties)?;
                    }
                    last = next;
                }
            }
        }
        graph.rebuild_rtree();
        graph.precomputed_paths = super::compute_paths(&graph);
        Ok(graph)
    }

    fn node_at(&self, graph: &mut Graph, p: [f32; 3]) -> Result<u16> {
        if let Some(k) = graph.nearest_node(p)
            && distance(graph.nodes[k].position, p) <= self.merge
        {
            return Ok(k as u16);
        }
        push_node(graph, p)
    }
}

/// [`Graph::add_node`] without building the R-tree again for every node.
fn push_node(graph: &mut Graph, position: [f32; 3]) -> Result<u16> {
    if !position.iter().all(|v| v.is_finite()) {
        return Err(bad("a point is not a number"));
    }
    if graph.nodes.len() >= u16::MAX as usize {
        return Err(bad(
            "the graph is full: split the roads into several graphs",
        ));
    }
    graph.nodes.push(super::Node {
        position,
        radius: NODE_RADIUS,
        flags: 0,
        properties: None,
        light_set: 0,
        links: Vec::new(),
        neighbour_links: Vec::new(),
    });
    Ok((graph.nodes.len() - 1) as u16)
}

fn join(graph: &mut Graph, a: u16, b: u16, properties: Option<u16>) -> Result<()> {
    graph.add_link(a as usize, b as usize, 0)?;
    let link = graph.nodes[a as usize]
        .links
        .last_mut()
        .expect("just added");
    link.properties = properties;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(roads: Vec<Road>) -> RoadPlan {
        RoadPlan {
            roads,
            parking: Vec::new(),
            spacing: default_spacing(),
            merge: default_merge(),
            connect: Vec::new(),
        }
    }

    fn road(points: &[[f32; 3]]) -> Road {
        Road::new(points.to_vec())
    }

    #[test]
    fn roads_meet_at_shared_points_and_are_split() {
        let graph = plan(vec![
            road(&[[0.0; 3], [50.0, 0.0, 0.0], [100.0, 0.0, 0.0]]),
            Road {
                one_way: true,
                lanes: 2,
                speed: 15.0,
                ..road(&[[50.4, 0.0, 0.0], [50.0, 0.0, 30.0]])
            },
        ])
        .build(Guid([7; 16]))
        .unwrap();
        assert_eq!(graph.flags, graph_flags::VEHICULAR);
        // Four points, two nodes in each half of the first road, one in the second.
        assert_eq!(graph.nodes.len(), 9);
        assert_eq!(graph.link_count(), 12 + 2);
        assert!(graph.problems().is_empty(), "{:?}", graph.problems());
        let back = Graph::parse(&graph.to_bytes().unwrap()).unwrap();
        assert_eq!(back, graph);
        // Both links of the second road share one instance; the first has none.
        assert_eq!(graph.property_instances.len(), 1);
        let marked = graph
            .links()
            .filter(|(_, l)| l.properties == Some(0))
            .count();
        assert_eq!(marked, 2);
        assert!(
            graph.property_instances[0]
                .values
                .contains(&PropertyValue::Float(15.0))
        );
    }

    #[test]
    fn a_parking_place_is_one_link_along_the_car() {
        let place = ParkingPlace {
            position: [10.0, 2.0, 5.0],
            heading: 90.0,
        };
        let graph = place.build(Guid([7; 16])).unwrap();
        assert_eq!(graph.flags, graph_flags::VEHICULAR_PARKING);
        assert_eq!((graph.nodes.len(), graph.link_count()), (2, 1));
        let (a, b) = (graph.nodes[0].position, graph.nodes[1].position);
        assert!(b[0] > a[0] && (b[2] - a[2]).abs() < 1e-5, "{a:?} {b:?}");
        assert!(graph.problems().is_empty(), "{:?}", graph.problems());
        assert_eq!(Graph::parse(&graph.to_bytes().unwrap()).unwrap(), graph);
    }

    #[test]
    fn a_closed_road_is_a_ring() {
        let graph = plan(vec![Road {
            closed: true,
            ..road(&[[0.0; 3], [15.0, 0.0, 0.0], [15.0, 0.0, 15.0]])
        }])
        .build(Guid([7; 16]))
        .unwrap();
        assert!(graph.nodes.iter().all(|n| n.links.len() == 2));
    }

    #[test]
    fn a_wrong_plan_says_what_is_wrong() {
        let build = |p: RoadPlan| p.build(Guid([7; 16])).unwrap_err().to_string();
        assert!(build(plan(vec![])).contains("no roads"));
        assert!(build(plan(vec![road(&[[1.0; 3]])])).contains("two points"));
        let mut wide = road(&[[0.0; 3], [9.0; 3]]);
        wide.lanes = 4;
        assert!(build(plan(vec![wide])).contains("lanes"));
        let line = road(&[[0.0; 3], [9.0; 3]]);
        assert!(build(plan(vec![line.clone(), line])).contains("exists"));
    }

    #[test]
    fn neighbour_links_get_a_slot() {
        let mut a = plan(vec![road(&[[0.0; 3], [10.0, 0.0, 0.0]])])
            .build(Guid([1; 16]))
            .unwrap();
        a.add_neighbour_link(1, Guid([2; 16]), 5, [20.0, 0.0, 0.0], None)
            .unwrap();
        assert!(
            a.add_neighbour_link(1, Guid([2; 16]), 5, [20.0, 0.0, 0.0], None)
                .is_err()
        );
        assert_eq!(a.neighbours, [Guid([2; 16])]);
        assert_eq!(a.nodes[1].neighbour_links[0].length, 10.0);
        assert!(a.problems().is_empty(), "{:?}", a.problems());
        assert_eq!(Graph::parse(&a.to_bytes().unwrap()).unwrap(), a);
    }
}
