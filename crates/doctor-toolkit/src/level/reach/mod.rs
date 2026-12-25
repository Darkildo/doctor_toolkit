//! Whether people find their way: the places where they appear, stand and
//! are sent to, against the navigation graphs of the ground.
//!
//! The game walks people along graphs of the type `ground`
//! (`docs/formats/navigation-graph.md` §5; the graphs of pavements have the
//! bit too). Which node it takes for a place that is on none is read from
//! the code only in part (`0x005FFEB0`: the nearest link), so the limits
//! here are measured on the places of the game itself: a place is called
//! wrong only when it is worse than those of the unchanged game
//! ([`check`]).

pub mod check;
pub mod people;
#[cfg(feature = "walk")]
pub mod stand;

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde::Serialize;

use crate::resource::graph::Graph;
use crate::resource::simgroup::Guid;

/// Farther than this from every node and link of a graph (on the plan) a
/// place is off the graphs, metres.
pub const OFF: f32 = 12.0;
/// A link nearer than this on the plan, but higher or lower than
/// [`HEIGHT`], belongs to another floor.
pub const HEIGHT: f32 = 3.0;

/// A graph with where it is.
struct Net {
    stream: usize,
    graph: Graph,
    /// Number of its first node among all nodes.
    first: usize,
    min: [f32; 3],
    max: [f32; 3],
}

/// The graphs people walk by, joined by their links into each other.
pub struct Nets {
    nets: Vec<Net>,
    /// Links that leave every node: its number, length.
    out: Vec<Vec<(usize, f32)>>,
    /// Part of the graphs a node is in, links taken both ways.
    part: Vec<usize>,
    /// How many nodes each part has.
    parts: Vec<usize>,
}

/// The place on the graphs nearest to a point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Near {
    /// Node among all of [`Nets`].
    #[serde(skip)]
    pub node: usize,
    /// Distance on the plan, metres.
    pub distance: f32,
    /// How far above the place it is, metres.
    pub above: f32,
    pub position: [f32; 3],
}

/// What is wrong with a place, or a way.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "reach", rename_all = "snake_case")]
pub enum Reach {
    /// There is a way; metres along the graphs, and from the places to them.
    Way { length: f32 },
    /// No graph of the ground is near the place.
    OffGraph { nearest: Option<Near> },
    /// The graph under or over the place is on another floor.
    OtherHeight { nearest: Near },
    /// The two places are on graphs that are not joined.
    NotJoined { from: Near, to: Near },
    /// There is a way only back: a drop or a one-way link lies between.
    OneWay { from: Near, to: Near },
}

impl Reach {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Way { .. })
    }

    /// The name of the kind, for texts in other languages.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Way { .. } => "way",
            Self::OffGraph { .. } => "off_graph",
            Self::OtherHeight { .. } => "other_height",
            Self::NotJoined { .. } => "not_joined",
            Self::OneWay { .. } => "one_way",
        }
    }

    /// The names of [`Self::name`], and what fills the places of a
    /// translated text.
    pub const NAMES: [&str; 5] = ["way", "off_graph", "other_height", "not_joined", "one_way"];

    pub fn parts(&self) -> Vec<(&'static str, String)> {
        let at = |p: [f32; 3]| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]);
        match self {
            Self::Way { length } => vec![("length", format!("{length:.0}"))],
            Self::OffGraph { nearest } => vec![(
                "far",
                nearest.map_or("—".into(), |n| format!("{:.1}", n.distance)),
            )],
            Self::OtherHeight { nearest: n } => vec![("above", format!("{:+.1}", n.above))],
            Self::NotJoined { from, to } | Self::OneWay { from, to } => {
                vec![("from", at(from.position)), ("to", at(to.position))]
            }
        }
    }

    /// One sentence about the way from one place to another.
    pub fn text(&self) -> String {
        let at = |p: [f32; 3]| format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]);
        match self {
            Self::Way { length } => format!("there is a way of {length:.0} m"),
            Self::OffGraph { nearest: Some(n) } => format!(
                "no navigation graph is near: the nearest point {} is {:.1} m away",
                at(n.position),
                n.distance
            ),
            Self::OffGraph { nearest: None } => {
                "there is no navigation graph for people here".to_owned()
            }
            Self::OtherHeight { nearest: n } => format!(
                "the navigation graph here is on another floor: {} is {:.1} m {}",
                at(n.position),
                n.above.abs(),
                if n.above > 0.0 { "higher" } else { "lower" }
            ),
            Self::NotJoined { from, to } => format!(
                "the navigation graphs do not join: no link leads from {} to {}",
                at(from.position),
                at(to.position)
            ),
            Self::OneWay { from, to } => format!(
                "the navigation graph leads only back: from {} there is no way to {}",
                at(from.position),
                at(to.position)
            ),
        }
    }
}

impl Nets {
    /// Joins graphs, given with their streams.
    pub fn of(graphs: Vec<(usize, Graph)>) -> Self {
        // A graph copied into several streams is one.
        let mut by_guid: HashMap<Guid, usize> = HashMap::new();
        let mut nets: Vec<Net> = Vec::new();
        let mut first = 0;
        for (stream, graph) in graphs {
            if graph.nodes.is_empty() || by_guid.contains_key(&graph.guid) {
                continue;
            }
            by_guid.insert(graph.guid, nets.len());
            let mut min = graph.nodes[0].position;
            let mut max = min;
            for n in &graph.nodes {
                for k in 0..3 {
                    min[k] = min[k].min(n.position[k]);
                    max[k] = max[k].max(n.position[k]);
                }
            }
            let count = graph.nodes.len();
            nets.push(Net {
                stream,
                graph,
                first,
                min,
                max,
            });
            first += count;
        }
        let mut out: Vec<Vec<(usize, f32)>> = vec![Vec::new(); first];
        for net in &nets {
            for (i, node) in net.graph.nodes.iter().enumerate() {
                let from = &mut out[net.first + i];
                for l in &node.links {
                    if usize::from(l.to) < net.graph.nodes.len() {
                        from.push((net.first + usize::from(l.to), l.length));
                    }
                }
                for l in &node.neighbour_links {
                    let other = net
                        .graph
                        .neighbours
                        .get(usize::from(l.neighbour))
                        .and_then(|g| by_guid.get(g));
                    if let Some(&n) = other
                        && usize::from(l.node) < nets[n].graph.nodes.len()
                    {
                        from.push((nets[n].first + usize::from(l.node), l.length));
                    }
                }
            }
        }
        let mut both: Vec<Vec<usize>> = vec![Vec::new(); first];
        for (i, links) in out.iter().enumerate() {
            for &(j, _) in links {
                both[i].push(j);
                both[j].push(i);
            }
        }
        let mut part = vec![usize::MAX; first];
        let mut parts = Vec::new();
        for start in 0..first {
            if part[start] != usize::MAX {
                continue;
            }
            let id = parts.len();
            parts.push(0);
            let mut queue = VecDeque::from([start]);
            part[start] = id;
            while let Some(i) = queue.pop_front() {
                parts[id] += 1;
                for &j in &both[i] {
                    if part[j] == usize::MAX {
                        part[j] = id;
                        queue.push_back(j);
                    }
                }
            }
        }
        Self {
            nets,
            out,
            part,
            parts,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nets.is_empty()
    }

    /// Graphs, nodes and separate parts.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.nets.len(), self.out.len(), self.parts.len())
    }

    /// How many nodes the part of a node has.
    pub fn part_size(&self, node: usize) -> usize {
        self.parts[self.part[node]]
    }

    /// The stream of the graph of a node.
    pub fn stream_of(&self, node: usize) -> usize {
        let n = self.nets.partition_point(|n| n.first <= node) - 1;
        self.nets[n].stream
    }

    /// The nearest places of the graphs within `reach` metres on the plan,
    /// one of each part and floor, the nearest first. A place counts as
    /// near inside the radius of a node.
    pub fn near(&self, at: [f32; 3], reach: f32) -> Vec<Near> {
        let mut best: BTreeMap<(usize, i64), Near> = BTreeMap::new();
        for net in &self.nets {
            let far = (0..3)
                .step_by(2)
                .any(|k| at[k] < net.min[k] - reach - 5.0 || at[k] > net.max[k] + reach + 5.0);
            if far {
                continue;
            }
            for (i, node) in net.graph.nodes.iter().enumerate() {
                let a = node.position;
                let mut consider = |p: [f32; 3], radius: f32, node: usize| {
                    let d = ((p[0] - at[0]).powi(2) + (p[2] - at[2]).powi(2)).sqrt();
                    let distance = (d - radius).max(0.0);
                    if distance > reach {
                        return;
                    }
                    let above = p[1] - at[1];
                    let key = (self.part[node], (above / HEIGHT).round() as i64);
                    let new = Near {
                        node,
                        distance,
                        above,
                        position: p,
                    };
                    let old = best.entry(key).or_insert(new);
                    if distance + above.abs() < old.distance + old.above.abs() {
                        *old = new;
                    }
                };
                consider(a, node.radius, net.first + i);
                for l in &node.links {
                    let Some(to) = net.graph.nodes.get(usize::from(l.to)) else {
                        continue;
                    };
                    let b = to.position;
                    let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
                    let len = dx * dx + dz * dz;
                    if len < 1e-6 {
                        continue;
                    }
                    let t = (((at[0] - a[0]) * dx + (at[2] - a[2]) * dz) / len).clamp(0.0, 1.0);
                    let p = [a[0] + dx * t, a[1] + (b[1] - a[1]) * t, a[2] + dz * t];
                    let radius = node.radius.min(to.radius);
                    let end = if t < 0.5 { i } else { usize::from(l.to) };
                    consider(p, radius, net.first + end);
                }
            }
        }
        let mut found: Vec<Near> = best.into_values().collect();
        found.sort_by(|a, b| {
            let key = |n: &Near| n.distance + n.above.abs();
            key(a).total_cmp(&key(b))
        });
        found
    }

    /// Where the graphs take a place up, or why they do not.
    pub fn place(&self, at: [f32; 3]) -> std::result::Result<Vec<Near>, Reach> {
        let all = self.near(at, OFF);
        let here: Vec<Near> = all
            .iter()
            .copied()
            .filter(|n| n.above.abs() <= HEIGHT)
            .collect();
        if !here.is_empty() {
            return Ok(here);
        }
        Err(match all.first() {
            Some(n) => Reach::OtherHeight { nearest: *n },
            None => Reach::OffGraph {
                nearest: self.near(at, 200.0).first().copied(),
            },
        })
    }

    /// The way from one place to another. A place off the graphs is told
    /// about that place alone: the first one first.
    pub fn way(&self, from: [f32; 3], to: [f32; 3]) -> Reach {
        let starts = match self.place(from) {
            Ok(n) => n,
            Err(e) => return e,
        };
        let ends = match self.place(to) {
            Ok(n) => n,
            Err(e) => return e,
        };
        self.between(&starts, &ends)
    }

    fn between(&self, starts: &[Near], ends: &[Near]) -> Reach {
        let from_start = self.lengths(starts);
        let best = ends
            .iter()
            .filter_map(|e| from_start.get(&e.node).map(|l| l + e.distance))
            .min_by(f32::total_cmp);
        if let Some(length) = best {
            return Reach::Way { length };
        }
        let (from, to) = (starts[0], ends[0]);
        let joined = starts
            .iter()
            .any(|s| ends.iter().any(|e| self.part[s.node] == self.part[e.node]));
        if joined {
            Reach::OneWay { from, to }
        } else {
            Reach::NotJoined { from, to }
        }
    }

    /// Lengths of the shortest ways from some places to every node.
    fn lengths(&self, starts: &[Near]) -> HashMap<usize, f32> {
        #[derive(PartialEq)]
        struct Step(f32, usize);
        impl Eq for Step {}
        impl Ord for Step {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
            }
        }
        impl PartialOrd for Step {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        let mut found: HashMap<usize, f32> = HashMap::new();
        let mut heap: std::collections::BinaryHeap<Step> =
            starts.iter().map(|s| Step(s.distance, s.node)).collect();
        while let Some(Step(d, i)) = heap.pop() {
            if found.contains_key(&i) {
                continue;
            }
            found.insert(i, d);
            for &(j, l) in &self.out[i] {
                if !found.contains_key(&j) {
                    heap.push(Step(d + l, j));
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests;
