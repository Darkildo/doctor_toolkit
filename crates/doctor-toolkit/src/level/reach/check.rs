//! The people of a level against its graphs and its collision: who cannot
//! get to the place he is sent to, who is put into a wall or into the air.
//!
//! The rules hold for the unchanged game: none of its characters who are
//! sent somewhere breaks them (`docs/analysis/game-bench.md` §91.4). A
//! place off the graphs is no fault by itself — the game puts guards on
//! roofs that no graph reaches; it is told, not counted.

#[cfg(feature = "walk")]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::Arc;

use serde::Serialize;

use super::people::{Errand, People, Sent, people};
use super::{HEIGHT, Nets, Reach};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::logic_graph::scope;
use crate::resource::graph::{Graph, TYPE_GRAPH, distance, graph_flags};
use crate::resource::simgroup::{Guid, SimGroup};
use crate::workspace::Workspace;

/// So near a place needs no graph: he walks straight to it.
const STRAIGHT: f32 = 5.0;

/// What is wrong with a place.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "trouble", rename_all = "snake_case")]
pub enum Trouble {
    /// He is sent to a place he does not get to.
    NoWay {
        errand: Errand,
        to: [f32; 3],
        /// The `GuardRelay` or `InterestingObject`.
        place: Guid,
        reach: Reach,
    },
    /// The place is inside something: the zone and the number of the object.
    InWall { stream: String, object: usize },
    /// Nothing is under the place.
    NoGround,
    /// The ground is far below the place, or the place is under it.
    Height { ground: f32 },
}

impl Trouble {
    pub fn text(&self) -> String {
        match self {
            Self::NoWay {
                errand, to, reach, ..
            } => format!(
                "he is sent to {} at ({:.1}, {:.1}, {:.1}) and does not get there: {}",
                match errand {
                    Errand::Post => "his post",
                    Errand::Scene => "a scene point",
                },
                to[0],
                to[1],
                to[2],
                reach.text()
            ),
            Self::InWall { stream, object } => {
                format!("the place is inside a wall: object {object} of {stream}")
            }
            Self::NoGround => "there is no ground under the place".to_owned(),
            Self::Height { ground } if *ground > 0.0 => {
                format!("the ground is {ground:.1} m below the place: he falls")
            }
            Self::Height { ground } => {
                format!("the place is {:.1} m under the ground", -ground)
            }
        }
    }
}

/// A place with something wrong.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub stream: String,
    /// The `SpawnPoint` or `GuardRelay`.
    pub object: Guid,
    pub at: [f32; 3],
    #[serde(flatten)]
    pub trouble: Trouble,
}

impl Finding {
    pub fn text(&self) -> String {
        format!(
            "the character of {} at ({:.1}, {:.1}, {:.1}): {}",
            self.object,
            self.at[0],
            self.at[1],
            self.at[2],
            self.trouble.text()
        )
    }
}

/// A place the graphs do not reach: whoever appears there stays there.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OffGraph {
    pub stream: String,
    pub object: Guid,
    pub at: [f32; 3],
    pub reach: Reach,
}

/// What to look at.
#[derive(Debug, Clone, Default)]
pub struct Params {
    /// A stream or a prefix of streams: only their characters are looked
    /// at. Empty for all of the game.
    pub streams: String,
    /// Look at the collision too (needs the feature `walk`).
    pub stand: bool,
}

/// What [`check`] found.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    /// Graphs of people, their nodes.
    pub graphs: usize,
    pub nodes: usize,
    /// Places where characters appear.
    pub spawns: usize,
    /// Posts with a place of their own.
    pub posts: usize,
    /// Characters who are sent somewhere when they appear.
    pub sent: usize,
    /// Places whose collision was looked at.
    pub stood: usize,
    pub findings: Vec<Finding>,
    /// The same of the unchanged game: that is how it has them, so they are
    /// not counted. Twelve of its places look wrong to the toolkit.
    pub as_in_game: Vec<Finding>,
    pub off_graph: Vec<OffGraph>,
}

/// The level of a stream: `gf2/queens` of `gf2/queens/local/ham/high/zone1`.
pub fn level_of(stream: &str) -> String {
    stream.split('/').take(2).collect::<Vec<_>>().join("/")
}

fn below(name: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || name == prefix
        || name
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The people and the graphs of a level.
pub struct LevelPeople {
    pub nets: Nets,
    /// The SimGroups with their streams.
    pub groups: Vec<(String, SimGroup)>,
    pub people: People,
}

impl LevelPeople {
    /// Reads `level` (`gf2/queens`) as the workspace has it, with what it
    /// adds.
    pub fn load(
        game: &GameInstance,
        index: &ResourceIndex,
        ws: Option<&Workspace>,
        level: &str,
    ) -> Result<Self> {
        let streams: Vec<usize> = (0..game.streams().len())
            .filter(|&s| below(&game.streams()[s].stream_name(), level))
            .collect();
        let wanted: BTreeSet<usize> = streams.iter().copied().collect();
        let at: Vec<Location> = index
            .entries
            .iter()
            .filter(|e| e.header.type_id == TYPE_SIMGROUP && wanted.contains(&(e.stream as usize)))
            .map(|e| Location {
                stream: e.stream as usize,
                resource: e.resource as usize,
            })
            .collect();
        let removed: BTreeSet<String> = ws
            .map(|w| w.removed().iter().map(ToString::to_string).collect())
            .unwrap_or_default();
        let gone = |stream: usize, resource: usize| {
            !removed.is_empty()
                && game
                    .open_stream(stream)
                    .ok()
                    .and_then(|f| f.layout().resources.get(resource).map(|r| r.header))
                    .is_some_and(|h| {
                        let name = game.streams()[stream].stream_name();
                        removed.contains(&crate::workspace::ResourceKey::new(&name, &h).to_string())
                    })
        };
        let (loaded, _) = scope::load(game, ws, &at);
        let mut groups: Vec<(String, SimGroup)> = loaded
            .into_iter()
            .filter(|g| !gone(g.location.stream, g.location.resource))
            .map(|g| {
                (
                    game.streams()[g.location.stream].stream_name(),
                    g.group.clone(),
                )
            })
            .collect();
        let (found, _) = crate::level::navgraph::graphs_of_streams(game, ws, &streams)?;
        let mut graphs: Vec<(usize, Graph)> = found
            .into_iter()
            .filter(|g| !gone(g.stream, g.resource))
            .map(|g| (g.stream, g.graph))
            .collect();
        // What the workspace adds is not in the files yet.
        for c in ws.iter().flat_map(|w| w.changes()) {
            let kind = c.key.type_id;
            if !c.is_added()
                || !(kind == TYPE_SIMGROUP || kind == TYPE_GRAPH)
                || !below(&c.key.stream, level)
                || in_files(game, &c.key)
            {
                continue;
            }
            let Some(data) = ws.map(|w| w.data(&c.key)).transpose()?.flatten() else {
                continue;
            };
            if kind == TYPE_GRAPH {
                if let Ok(g) = Graph::parse(&data) {
                    graphs.push((usize::MAX, g));
                }
            } else if let Ok(g) = SimGroup::parse(&data) {
                groups.push((c.key.stream.clone(), g));
            }
        }
        graphs.retain(|(_, g)| g.flags & graph_flags::GROUND_PATHING != 0);
        let refs: Vec<&SimGroup> = groups.iter().map(|(_, g)| g).collect();
        let people = people(&refs);
        Ok(Self {
            nets: Nets::of(graphs),
            groups,
            people,
        })
    }

    /// Whether he gets to where he is sent; `None` when he does.
    fn no_way(&self, s: &Sent) -> Option<Reach> {
        let straight = distance(s.from, s.to);
        if straight <= s.near.max(STRAIGHT) && (s.from[1] - s.to[1]).abs() <= HEIGHT {
            return None;
        }
        let reach = self.nets.way(s.from, s.to);
        (!reach.is_ok()).then_some(reach)
    }

    /// Whether the same is wrong with these characters, or at least the same
    /// place is one of theirs.
    fn has(&self, f: &Finding) -> bool {
        match &f.trouble {
            Trouble::NoWay { place, reach, .. } => self.people.sent.iter().any(|s| {
                s.spawn == f.object
                    && s.place == *place
                    && self.no_way(s).is_some_and(|r| r.name() == reach.name())
            }),
            _ => (self.people.spawns.iter())
                .any(|(.., at)| at.map(f32::to_bits) == f.at.map(f32::to_bits)),
        }
    }

    /// Everything the graphs say about the characters of some streams.
    fn look(&self, streams: &str, out: &mut Report) {
        let (graphs, nodes, _) = self.nets.counts();
        out.graphs += graphs;
        out.nodes += nodes;
        for s in &self.people.sent {
            let stream = &self.groups[s.group].0;
            if !below(stream, streams) {
                continue;
            }
            out.sent += 1;
            if let Some(reach) = self.no_way(s) {
                out.findings.push(Finding {
                    stream: stream.clone(),
                    object: s.spawn,
                    at: s.from,
                    trouble: Trouble::NoWay {
                        errand: s.errand,
                        to: s.to,
                        place: s.place,
                        reach,
                    },
                });
            }
        }
        for (k, guid, at) in &self.people.spawns {
            let stream = &self.groups[*k].0;
            if !below(stream, streams) {
                continue;
            }
            out.spawns += 1;
            if let Err(reach) = self.nets.place(*at) {
                out.off_graph.push(OffGraph {
                    stream: stream.clone(),
                    object: *guid,
                    at: *at,
                    reach,
                });
            }
        }
        out.posts += self
            .people
            .posts
            .iter()
            .filter(|(k, ..)| below(&self.groups[*k].0, streams))
            .count();
    }

    /// Whether the graphs say the same as the collision: people walk where
    /// the graphs go, whatever the toolkit sees there (a floor whose
    /// collision comes from elsewhere, a crate that is moved away).
    #[cfg(feature = "walk")]
    fn agrees(&self, f: &Finding) -> bool {
        match f.trouble {
            Trouble::InWall { .. } => !self
                .nets
                .near(f.at, 0.5)
                .iter()
                .any(|n| n.above.abs() <= 1.5),
            _ => self.nets.place(f.at).is_err(),
        }
    }

    /// The places of `streams` where somebody appears. A post is no such
    /// place: it is the middle of the ground its guard keeps to.
    #[cfg(feature = "walk")]
    fn places(&self, streams: &str) -> Vec<Standing<'_>> {
        self.people
            .spawns
            .iter()
            .map(|(k, guid, at)| (self.groups[*k].0.as_str(), *guid, *at))
            .filter(|(s, ..)| below(s, streams))
            .collect()
    }
}

fn in_files(game: &GameInstance, key: &crate::workspace::ResourceKey) -> bool {
    game.find_stream(&key.stream)
        .and_then(|s| game.open_stream(s).ok())
        .is_some_and(|f| key.find_in(f.layout()).is_some())
}

/// Looks at the characters of some streams.
pub fn check(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    params: &Params,
) -> Result<Report> {
    let streams = params
        .streams
        .trim()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let streams = streams.trim_end_matches(".str").trim_end_matches('/');
    let mut out = Report::default();
    let mut levels: BTreeSet<String> = game
        .streams()
        .iter()
        .map(|s| s.stream_name())
        .filter(|n| below(n, streams))
        .map(|n| level_of(&n))
        .collect();
    levels.extend(
        ws.changes()
            .filter(|c| below(&c.key.stream, streams))
            .map(|c| level_of(&c.key.stream)),
    );
    if levels.is_empty() {
        return Err(crate::Error::InvalidArgument(format!(
            "no stream `{streams}` in the game"
        )));
    }
    for level in levels {
        let people = LevelPeople::load(game, index, Some(ws), &level)?;
        people.look(streams, &mut out);
        #[cfg(feature = "walk")]
        if params.stand {
            let places = people.places(streams);
            out.stood += places.len();
            let found = stands(game, index, ws, &places)?;
            out.findings
                .extend(found.into_iter().filter(|f| people.agrees(f)));
        }
    }
    out.findings.sort_by(|a, b| a.stream.cmp(&b.stream));
    // What the game has already is no fault of the workspace.
    let levels: BTreeSet<String> = (out.findings.iter()).map(|f| level_of(&f.stream)).collect();
    for level in levels {
        let before = LevelPeople::load(game, index, None, &level)?;
        let (own, new) = std::mem::take(&mut out.findings)
            .into_iter()
            .partition(|f| level_of(&f.stream) == level && before.has(f));
        out.findings = new;
        out.as_in_game.extend::<Vec<Finding>>(own);
    }
    Ok(out)
}

/// A place where somebody appears: stream, `SpawnPoint`, where.
#[cfg(feature = "walk")]
type Standing<'a> = (&'a str, Guid, [f32; 3]);

/// The places that are in a wall or have no ground.
#[cfg(feature = "walk")]
fn stands(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    places: &[Standing<'_>],
) -> Result<Vec<Finding>> {
    use super::stand::{DROP, UNDER, scene, stand};
    let mut by_zones: BTreeMap<Vec<usize>, Vec<&Standing<'_>>> = BTreeMap::new();
    for p in places {
        let mut zones = crate::npc::near_zones(game, index, ws, p.0, p.2);
        zones.sort_unstable();
        by_zones.entry(zones).or_default().push(p);
    }
    let mut out = Vec::new();
    for (zones, places) in by_zones {
        if zones.is_empty() {
            continue;
        }
        let points: Vec<[f32; 3]> = places.iter().map(|p| p.2).collect();
        let scene = scene(game, index, Some(ws), &zones, &points)?;
        // Without collision nobody can tell.
        if scene.stats.built == 0 {
            continue;
        }
        for (stream, object, at) in places {
            let s = stand(game, &scene, *at);
            let trouble = match (s.inside, s.ground) {
                (Some(i), _) => Trouble::InWall {
                    stream: i.stream,
                    object: i.object,
                },
                (None, None) => Trouble::NoGround,
                (None, Some(g)) if !(-UNDER..=DROP).contains(&g) => Trouble::Height { ground: g },
                _ => continue,
            };
            out.push(Finding {
                stream: (*stream).to_owned(),
                object: *object,
                at: *at,
                trouble,
            });
        }
    }
    Ok(out)
}

/// One place of a level that is no object of the game: a goal, a door.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Looked {
    pub at: [f32; 3],
    /// Why people do not walk there; none when they do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reach: Option<Reach>,
}

impl LevelPeople {
    /// Whether people walk to a place.
    pub fn place(&self, at: [f32; 3]) -> Looked {
        Looked {
            at,
            reach: self.nets.place(at).err(),
        }
    }

    /// The characters of these streams who do not get to where they are
    /// sent: the `SpawnPoint`, why.
    pub fn lost_in(&self, streams: &BTreeSet<&str>) -> Vec<(String, Reach)> {
        self.people
            .sent
            .iter()
            .filter(|s| streams.contains(self.groups[s.group].0.as_str()))
            .filter_map(|s| Some((s.spawn.to_string(), self.no_way(s)?)))
            .collect()
    }

    /// Where the characters who appear at a `SpawnPoint` are sent and do not
    /// get.
    pub fn not_reached(&self, spawn: Guid) -> Vec<(Errand, Reach)> {
        self.people
            .sent
            .iter()
            .filter(|s| s.spawn == spawn)
            .filter_map(|s| Some((s.errand, self.no_way(s)?)))
            .collect()
    }
}

/// What the workspace made wrong with the people of the levels it changes:
/// `(stream, text)`. What the game has already is not told.
pub fn findings(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
) -> Result<Vec<(String, String)>> {
    let mut levels: BTreeSet<String> = BTreeSet::new();
    for c in ws.changes() {
        let touches = match c.key.type_id {
            TYPE_GRAPH => true,
            TYPE_SIMGROUP => {
                c.removed
                    || ws
                        .data(&c.key)?
                        .is_none_or(|d| SimGroup::parse(&d).is_ok_and(|g| has_people(&g)))
            }
            _ => false,
        };
        if touches {
            levels.insert(level_of(&c.key.stream));
        }
    }
    let mut out = Vec::new();
    for level in levels {
        let now = LevelPeople::load(game, index, Some(ws), &level)?;
        let before = LevelPeople::load(game, index, None, &level)?;
        let mut a = Report::default();
        now.look("", &mut a);
        #[cfg(feature = "walk")]
        {
            // Only places the game does not have: the rest stood there.
            let known: BTreeSet<[u32; 3]> = before
                .places("")
                .into_iter()
                .map(|(.., p)| p.map(f32::to_bits))
                .collect();
            let mut new = now.places("");
            new.retain(|(.., p)| !known.contains(&p.map(f32::to_bits)));
            if !new.is_empty() {
                let staged = crate::npc::check::with_new_land(game, index, ws)
                    .map_err(crate::Error::InvalidArgument)?;
                let own = (Arc::new(game.clone()), index);
                let (game, index) = staged.as_ref().map_or((&own.0, own.1), |(g, i)| (g, i));
                let found = stands(game, index, ws, &new)?;
                a.findings
                    .extend(found.into_iter().filter(|f| now.agrees(f)));
            }
        }
        for f in a.findings.iter().filter(|f| !before.has(f)) {
            out.push((f.stream.clone(), f.text()));
        }
    }
    Ok(out)
}

fn has_people(g: &SimGroup) -> bool {
    use crate::npc::class;
    g.objects.iter().any(|o| {
        [
            class::SPAWN,
            class::GUARD,
            class::INTEREST,
            class::INTEREST_RELAY,
        ]
        .contains(&o.class)
    })
}
