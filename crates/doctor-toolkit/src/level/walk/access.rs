//! Static accessibility of a neighbourhood. Sample the floor, then grow a
//! connected set of standing capsules out from the entrance. A cell can
//! have several floors. No assumption that doors move or that scripts run.
use super::physics::{BodySize, V3, World};
use crate::hash::sdbm;
use crate::level::Level;
use crate::npc;
use crate::toc::guid_hash;
use std::collections::{HashMap, HashSet};

const DOOR: u32 = sdbm(b"door");
const TRIGGER: u32 = sdbm(b"triggerbase");
const SPAWN: u32 = sdbm(b"spawnpoint");
const MAX_CELLS: usize = 32_000;
pub const MAX_RADIUS: f32 = 40.;
pub const MAX_TARGETS: usize = 256;

/// A spatial object to check, identified within the loaded level.
#[derive(Clone, Debug)]
pub struct Target {
    pub at: V3,
    pub object: (usize, usize),
    pub kind: Kind,
}
#[derive(Clone, Debug)]
pub enum Kind {
    Spawn,
    Trigger {
        enabled: bool,
        input: bool,
        output: bool,
        volume: Volume,
    },
    Door {
        locked: bool,
        initially_open: bool,
        motion: Motion,
        player_only: bool,
        stream: Option<u32>,
        normal: V3,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DoorState {
    #[default]
    Closed,
    Initial,
    Open,
}

#[derive(Debug, Clone, Copy)]
pub enum Motion {
    Slide(V3),
    Hinged,
    Unknown,
}

impl Motion {
    fn of(kind: u32, distance: f32, matrix: &crate::level::RowMatrix) -> Self {
        let (axis, sign) = match kind {
            0 => return Self::Hinged,
            1 => (0, -1.),
            2 => (0, 1.),
            3 => (1, 1.),
            _ => return Self::Unknown,
        };
        let row = matrix[axis];
        let length = row[0].hypot(row[1]).hypot(row[2]);
        if !(length.is_finite() && length > 0.001 && distance > 0. && distance <= 100.) {
            return Self::Unknown;
        }
        Self::Slide(std::array::from_fn(|i| sign * distance * (row[i] / length)))
    }
}

/// A temporary world for one door state. Never changes the walk mode or
/// project. A guessed or absent collision is recorded by object so the
/// caller can show where and why the route is uncertain.
pub struct Doors {
    pub changed: Option<World>,
    pub issues: HashMap<(usize, usize), Issue>,
    pub count: usize,
}

impl Doors {
    pub fn simulate(world: &World, targets: &[Target], state: DoorState) -> Self {
        let mut issues = HashMap::new();
        let mut offsets = HashMap::new();
        let mut count = 0;
        let solid: HashSet<_> = world
            .solid_owners()
            .filter(|o| o.layer == 0)
            .map(|o| o.object)
            .collect();
        for t in targets {
            let Kind::Door {
                initially_open,
                motion,
                ..
            } = t.kind
            else {
                continue;
            };
            count += 1;
            if !solid.contains(&t.object) {
                issues.insert(t.object, Issue::MissingDoorCollision);
                continue;
            }
            if state == DoorState::Closed || state == DoorState::Initial && !initially_open {
                continue;
            }
            match motion {
                Motion::Slide(delta) => {
                    offsets.insert(t.object, Some(delta));
                }
                Motion::Hinged => {
                    // The game raycasts for the angle at runtime. Suppress
                    // only this leaf, never the frame or the ground layer.
                    offsets.insert(t.object, None);
                    issues.insert(t.object, Issue::HingeEstimate);
                }
                Motion::Unknown => {
                    issues.insert(t.object, Issue::UnknownMotion);
                }
            }
        }
        let changed = (!offsets.is_empty()).then(|| {
            world.shifted(|o| {
                if o.layer == 0
                    && let Some(delta) = offsets.get(&o.object)
                {
                    return *delta;
                }
                Some([0.; 3])
            })
        });
        Self {
            changed,
            issues,
            count,
        }
    }
}

/// World axes with the lengths stored by TriggerBox, or a TriggerSphere.
#[derive(Clone, Copy, Debug)]
pub enum Volume {
    Box([V3; 3]),
    Sphere(f32),
}
impl Volume {
    fn half_height(self) -> f32 {
        match self {
            Self::Box(rows) => rows.iter().map(|r| r[1].abs()).sum::<f32>() * 0.5,
            Self::Sphere(r) => r,
        }
    }

    /// The standing player can touch the edge even when a wall crosses
    /// the centre. Project the capsule onto the axes of a rotated box.
    fn touches(self, at: V3, feet: V3, body: &BodySize) -> bool {
        let d = [
            at[0] - feet[0],
            at[1] - feet[1] - body.height * 0.5,
            at[2] - feet[2],
        ];
        let half = (body.height * 0.5 - body.radius).max(0.);
        match self {
            Self::Sphere(r) => {
                d[0].hypot(d[2]).hypot((d[1].abs() - half).max(0.)) <= r + body.radius
            }
            Self::Box(rows) => rows.iter().all(|n| {
                let len = n[0].hypot(n[1]).hypot(n[2]);
                let dot = (d[0] * n[0] + d[1] * n[1] + d[2] * n[2]).abs();
                len > 0. && dot <= len * (len * 0.5 + body.radius) + half * n[1].abs()
            }),
        }
    }
}

/// Only objects with an explicit position. An object with an implicit
/// identity transform is not evidence that somebody spawns at (0,0,0).
pub fn targets(level: &Level, from: V3, radius: f32) -> Vec<Target> {
    let mut list = Vec::new();
    for (g, group) in level.groups.iter().enumerate() {
        let sg = &group.group;
        for obj in &group.objects {
            let Some(m) = obj.transform.filter(|_| obj.has_matrix) else {
                continue;
            };
            let at = [m[3][0], m[3][1], m[3][2]];
            if !at.iter().all(|v| v.is_finite()) || horizontal(from, at) > radius {
                continue;
            }
            let o = &sg.objects[obj.index];
            let has = |c| sg.object_packets(o).any(|p| p.class.0 == c);
            let kind = if has(DOOR) {
                let flags = npc::word(sg, o, DOOR, 8).unwrap_or_default();
                let len = m[2][0].hypot(m[2][2]).max(1e-5);
                Kind::Door {
                    locked: flags & 1 != 0,
                    initially_open: flags & 0x400 != 0,
                    motion: Motion::of(
                        npc::word(sg, o, DOOR, 10).unwrap_or_default(),
                        f32::from_bits(npc::word(sg, o, DOOR, 7).unwrap_or_default()),
                        &m,
                    ),
                    player_only: flags & 0x40 != 0,
                    stream: npc::guid(sg, o, DOOR, 23).map(|id| guid_hash(&id.0)),
                    normal: [m[2][0] / len, 0., m[2][2] / len],
                }
            } else if has(SPAWN) {
                Kind::Spawn
            } else if has(TRIGGER) {
                let flags = npc::word(sg, o, TRIGGER, 8).unwrap_or_default();
                let msg = |i| npc::string(sg, o, TRIGGER, i).is_some();
                Kind::Trigger {
                    enabled: flags & 1 != 0,
                    input: msg(0) || msg(1),
                    output: msg(4) || (flags & 4 != 0 && msg(7)),
                    volume: if obj.class == sdbm(b"triggersphere") {
                        Volume::Sphere(m[0][0].hypot(m[0][1]).hypot(m[0][2]) * 0.5)
                    } else {
                        Volume::Box(super::physics::Affine::from_rows(&m).cols)
                    },
                }
            } else {
                continue;
            };
            list.push(Target {
                at,
                object: (g, obj.index),
                kind,
            });
        }
    }
    list.sort_by(|a, b| horizontal(a.at, from).total_cmp(&horizontal(b.at, from)));
    list
}

#[derive(Clone, Debug, PartialEq)]
pub enum Issue {
    MissingDoorCollision,
    HingeEstimate,
    UnknownMotion,
    Locked,
    PlayerOnly,
    MissingInterior(u32),
    NoSignal,
    Disabled,
    NoOutput,
    Inside,
    NoFloor,
    BelowFloor,
    AboveFloor,
    HighStep(f32),
    NoApproach,
    OffGraph,
}

fn horizontal(a: V3, b: V3) -> f32 {
    (a[0] - b[0]).hypot(a[2] - b[2])
}

/// Find the floor in metres relative to the anchor. A solid surface above
/// the anchor can indicate a buried spawn, not necessarily a higher floor.
fn floor(world: &World, p: V3, up: f32, down: f32) -> Option<f32> {
    let d = world.below([p[0], p[1] + up, p[2]], up + down)?.0;
    (d > 0.001).then_some(p[1] + up - d)
}

pub fn inspect(
    world: &World,
    body: &BodySize,
    target: &Target,
    streams: &HashSet<u32>,
) -> Vec<Issue> {
    let mut issues = vec![];
    let at = target.at;
    match target.kind {
        Kind::Door {
            locked,
            player_only,
            stream,
            normal,
            ..
        } => {
            if locked {
                issues.push(Issue::Locked);
            }
            if player_only {
                issues.push(Issue::PlayerOnly);
            }
            if let Some(s) = stream
                && !streams.contains(&s)
            {
                issues.push(Issue::MissingInterior(s));
            }
            // Sample both sides of the leaf instead of standing in it.
            let side = |d: f32| {
                floor(
                    world,
                    [at[0] + normal[0] * d, at[1], at[2] + normal[2] * d],
                    1.,
                    3.,
                )
            };
            match (side(-0.75), side(0.75)) {
                (Some(a), Some(b)) if (a - b).abs() > body.step => {
                    issues.push(Issue::HighStep((a - b).abs()))
                }
                (Some(_), Some(_)) => {}
                _ => issues.push(Issue::NoFloor),
            }
        }
        Kind::Spawn => {
            match floor(world, at, 0.6, 6.) {
                None => issues.push(Issue::NoFloor),
                Some(y) if y > at[1] + 0.3 => issues.push(Issue::BelowFloor),
                Some(y) if at[1] - y > super::super::reach::stand::DROP => {
                    issues.push(Issue::AboveFloor)
                }
                _ => {}
            }
            if world
                .overlapping(body, [at[0], at[1] + 0.08, at[2]])
                .is_some()
            {
                issues.push(Issue::Inside);
            }
        }
        Kind::Trigger {
            enabled,
            input,
            output,
            volume,
        } => {
            let half_height = volume.half_height();
            if !enabled {
                issues.push(if input {
                    Issue::Disabled
                } else {
                    Issue::NoSignal
                });
            }
            if !output {
                issues.push(Issue::NoOutput);
            }
            match floor(
                world,
                at,
                0.5,
                half_height.clamp(0., 100.) + body.height + 8.,
            ) {
                None => issues.push(Issue::NoFloor),
                Some(y) if y + body.height < at[1] - half_height => issues.push(Issue::AboveFloor),
                Some(y) if y > at[1] + half_height => issues.push(Issue::BelowFloor),
                _ => {}
            }
        }
    }
    issues
}

struct Cell {
    feet: V3,
    parent: usize,
}

/// Breadth-first search over a horizontal grid. Heights are in the key so
/// a roof above a reachable ground floor does not become reachable too.
#[derive(Default)]
pub struct AreaMap {
    cells: Vec<Cell>,
    pub limited: bool,
    pub obstacles: Vec<V3>,
}

impl AreaMap {
    pub fn explore(
        world: &World,
        body: &BodySize,
        from: V3,
        radius: f32,
        cancelled: impl Fn() -> bool,
    ) -> Self {
        let mut map = Self::default();
        if !from.iter().all(|p| p.is_finite()) || !radius.is_finite() {
            return map;
        }
        let Some(y) = floor(world, from, 0.55, 1.5) else {
            return map;
        };
        let start = [from[0], y, from[2]];
        // Test the body above the step. The foot ray still requires a
        // supporting surface within a step at every cell.
        let lift = body.step.min(body.height - 2. * body.radius).max(0.);
        let clearance = BodySize {
            height: body.height - lift,
            ..*body
        };
        let fits = |p: V3| {
            world
                .overlapping(&clearance, [p[0], p[1] + lift + 0.02, p[2]])
                .is_none()
        };
        if !fits(start) {
            return map;
        }
        let step = body.radius.clamp(0.15, 0.4);
        let rise = body.step.min(1.5) + 0.01;
        let extent = radius.clamp(0., MAX_RADIUS);
        let mut visited = HashSet::new();
        let key = |p: V3| {
            (
                ((p[0] - from[0]) / step).round() as i32,
                (p[1] * 5.).round() as i32,
                ((p[2] - from[2]) / step).round() as i32,
            )
        };
        visited.insert(key(start));
        map.cells.push(Cell {
            feet: start,
            parent: 0,
        });
        let mut head = 0;
        while head < map.cells.len() {
            if map.cells.len() >= MAX_CELLS || (head.is_multiple_of(64) && cancelled()) {
                map.limited = true;
                break;
            }
            let p = map.cells[head].feet;
            for (dx, dz) in [(0., step), (0., -step), (step, 0.), (-step, 0.)] {
                let mut next = [p[0] + dx, p[1], p[2] + dz];
                if horizontal(start, next) > extent {
                    continue;
                }
                let Some(y) = floor(world, next, rise, rise) else {
                    if map.obstacles.len() < 1000 {
                        map.obstacles.push(next);
                    }
                    continue;
                };
                next[1] = y;
                if !visited.insert(key(next)) {
                    continue;
                }
                if fits(next) {
                    map.cells.push(Cell {
                        feet: next,
                        parent: head,
                    });
                } else if map.obstacles.len() < 1000 {
                    map.obstacles.push(next);
                }
            }
            head += 1;
        }
        map
    }

    pub fn count(&self) -> usize {
        self.cells.len()
    }

    pub fn path(&self, to: V3, tolerance: f32, up: f32, down: f32) -> Option<Vec<V3>> {
        let mut i = self.cells.iter().position(|c| {
            horizontal(c.feet, to) <= tolerance
                && c.feet[1] >= to[1] - down
                && c.feet[1] <= to[1] + up
        })?;
        let mut path = vec![self.cells[i].feet];
        while i != 0 {
            i = self.cells[i].parent;
            path.push(self.cells[i].feet);
        }
        path.reverse();
        Some(path)
    }

    pub fn approach(&self, t: &Target, body: &BodySize) -> bool {
        let (r, up, down) = match t.kind {
            Kind::Spawn => (0.6, 0.5, 0.5),
            Kind::Door { .. } => (1.2, 0.6, 2.0),
            Kind::Trigger { volume, .. } => {
                return self
                    .cells
                    .iter()
                    .any(|c| volume.touches(t.at, c.feet, body));
            }
        };
        self.path(t.at, r, up, down).is_some()
    }
}
