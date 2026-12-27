//! Side missions anchored to a real city block or strategy venue.
use super::{
    Fail, Goal, GoalKind, MissionSpec, Place, Repeat, Rescue, Reward, Start, Text, Wave, bad,
};
use crate::Result;
use crate::level::block::{BlockPlan, Facing, Purpose};
use crate::level::{TYPE_SIMGROUP, block_apply, building_access::Leaf};
use crate::resource::graph::{Graph, TYPE_GRAPH, graph_flags};
use crate::resource::simgroup::SimGroup;
use crate::workspace::Workspace;
use serde::{Deserialize, Serialize};

/// The Queens city filter used by the original mission wizard.
pub const CARMINE: &str = "5f9bc836c0f39f1e5045525259363338";

fn line(en: &str, ru: &str) -> Text {
    let mut t = Text::new(en);
    t.translations.insert("ru".into(), ru.into());
    t
}

/// Remember the bank's frame in the description, so a stale mission does
/// not silently place a recruit in empty space or in another district.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Bank {
    block: String,
    centre: [f32; 3],
    facing: Facing,
    width: f32,
    depth: f32,
    /// New templates require both actors to reach the side exit.
    /// Older JSON deliberately keeps its player-only extraction.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub escort: bool,
}

impl Bank {
    pub fn stream(&self, level: &str) -> String {
        format!("{level}/new/{}", self.block)
    }

    fn at(&self, side: f32, front: f32) -> [f32; 3] {
        let [x, y, z] = self.centre;
        let [dx, dz] = self.facing.direction();
        [
            x - dz * side + dx * front,
            y + 0.04,
            z + dx * side + dz * front,
        ]
    }

    /// Transform a local box so its long side turns with the facade.
    fn size(&self, [w, h, d]: [f32; 3]) -> [f32; 3] {
        if self.facing.direction()[0] == 0. {
            [w, h, d]
        } else {
            [d, h, w]
        }
    }

    /// The recruit can take a wider line around the corner than the player.
    /// The inside edge stays half a metre outside the wall.
    pub(super) fn extraction(&self) -> Place {
        Place {
            position: self.at(self.width * 0.5 + 5., 0.),
            size: self.size([9., 5., 12.]),
        }
    }

    pub(super) fn check(&self, spec: &MissionSpec) -> Result<()> {
        if self.block.is_empty()
            || self.block.len() > 48
            || !self
                .block
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            || !self.centre.iter().all(|c| c.is_finite())
            || !(12.0..=36.0).contains(&self.width)
            || !(10.0..=28.0).contains(&self.depth)
        {
            return Err(bad("invalid bank frame"));
        }
        let [dx, dz] = self.facing.direction();
        let [x, y, z] = self.centre;
        // The partitions end at local X = -2; the clear corridor runs
        // down Z = 0. A changed marker also moves the real spawn point.
        let local = |i: usize| {
            let [a, b, c] = spec.goals[i].marker().expect("checked place");
            (
                dx * (c - z) - dz * (a - x),
                dx * (a - x) + dz * (c - z),
                b - y,
            )
        };
        let (side, front, h) = local(0);
        let tolerance = if self.escort { 2.01 } else { 1.5 };
        if side.abs() > 0.55 || (front - self.depth * 0.5).abs() > tolerance || h.abs() > 1.5 {
            return Err(bad("put the first goal at the bank entrance"));
        }
        let (side, front, h) = local(1);
        if !(-self.width * 0.5 + 0.9..=-2.9).contains(&side) || front.abs() > 1.0 || h.abs() > 0.15
        {
            return Err(bad("put the hostage on the vault floor"));
        }
        let (side, front, h) = local(2);
        let max_side = if self.escort { 4. } else { 1.5 };
        if !(0.7..=max_side).contains(&(side - self.width * 0.5))
            || front.abs() > 0.8
            || h.abs() > 1.5
        {
            return Err(bad("put extraction just outside the bank's side exit"));
        }
        let GoalKind::Reach(exit) = spec.goals[2].kind else {
            unreachable!()
        };
        let [w, _, d] = self.size(exit.size);
        if self.escort && (w > 8. || d > 10.) {
            return Err(bad("keep the player close to the side exit"));
        }
        if w * 0.5 >= side - self.width * 0.5 {
            return Err(bad("extraction must not trigger inside the bank"));
        }
        Ok(())
    }

    /// Check both directed edges at every turn from the porch through
    /// the strong room to the side exit. The stock district's outdoor
    /// graph alone is insufficient to identify a bank.
    fn has_route(&self, graph: &Graph) -> bool {
        if graph.flags & graph_flags::PED == 0 {
            return false;
        }
        let x = self.width * 0.5;
        let z = self.depth * 0.5;
        let nodes = [
            self.at(0., z + 1.),
            self.at(0., z - 0.9),
            self.at(0., 0.),
            self.at(-1., 0.),
            self.at(-(x + 2.) * 0.5, 0.),
            self.at(x - 1., 0.),
            self.at(x + 1., 0.),
        ]
        .map(|at| {
            graph
                .nodes
                .iter()
                .position(|node| point_near(node.position, at, 0.01))
        });
        [(0, 1), (1, 2), (2, 3), (3, 4), (2, 5), (5, 6)]
            .into_iter()
            .all(|(a, b)| {
                let (Some(a), Some(b)) = (nodes[a], nodes[b]) else {
                    return false;
                };
                let leads = |from: usize, to: usize| {
                    graph.nodes[from]
                        .links
                        .iter()
                        .any(|link| usize::from(link.to) == to)
                };
                leads(a, b) && leads(b, a)
            })
    }

    /// Check the installed model, not just the presence of the stream.
    pub(super) fn check_workspace(&self, ws: &Workspace, level: &str) -> Result<()> {
        let stream = self.stream(level);
        let [dx, dz] = self.facing.direction();
        let mut shell = false;
        let mut route = false;
        let entrance = self.at(0., self.depth * 0.5);
        for change in ws
            .new_stream_resources(&stream)
            .into_iter()
            .filter(|c| matches!(c.key.type_id, TYPE_SIMGROUP | TYPE_GRAPH) && !c.removed)
        {
            let Some(data) = ws.data(&change.key)? else {
                continue;
            };
            if change.key.type_id == TYPE_GRAPH {
                route |= self.has_route(&Graph::parse(&data)?);
                continue;
            }
            let g = SimGroup::parse(&data)?;
            for o in &g.objects {
                let (Some(model), Some(m)) = (g.model(o), g.transform(o)) else {
                    continue;
                };
                let [x, y, z, _] = m[3];
                if o.class == crate::hash::string_id("Door") && point_near([x, y, z], entrance, 0.5)
                {
                    return Err(bad(
                        "the bank entrance has a door, use the locked-door rescue instead",
                    ));
                }
                if m[3][..3] != self.centre
                    || m[0] != [-dz, 0., dx, 0.]
                    || m[2] != [-dx, 0., -dz, 0.]
                {
                    continue;
                }
                let [min, max] = block_apply::added_bounds(ws, &stream, model, &m)?;
                let width = dz.abs() * (max[0] - min[0]) + dx.abs() * (max[2] - min[2]);
                let depth = dx.abs() * (max[0] - min[0]) + dz.abs() * (max[2] - min[2]);
                // A stair projects 2.4 m beyond the back of a taller bank.
                if (width - self.width).abs() < 0.1
                    && (self.depth - 0.1..=self.depth + 2.5).contains(&depth)
                {
                    shell = true;
                }
            }
        }
        if shell && route {
            return Ok(());
        }
        Err(bad(format!(
            "create the bank in {stream} first, then reload its current block plan"
        )))
    }
}

fn point_near(a: [f32; 3], b: [f32; 3], tolerance: f32) -> bool {
    a.into_iter()
        .zip(b)
        .all(|(x, y)| (x - y).abs() <= tolerance)
}

/// A free entrance, a new recruit inside the vault and extraction
/// through the side opening. Repositioning/rotating the bank recalculates
/// all the points, including enemy posts. No story object is addressed.
pub fn bank_rescue(plan: &BlockPlan, lot_id: u32) -> Result<MissionSpec> {
    plan.validate()?;
    let lot = plan
        .lots
        .iter()
        .find(|l| l.id == lot_id)
        .ok_or_else(|| bad("select a bank lot"))?;
    let b = &lot.building;
    if lot.usage().purpose != Purpose::Bank
        || !b.vault
        || b.access.leaf != Leaf::None
        || !b.access.navigation
    {
        return Err(bad(
            "select a bank with a vault, an empty doorway and pedestrian navigation",
        ));
    }
    let bank = Bank {
        block: plan.spec.id.clone(),
        centre: lot.position,
        facing: lot.facing,
        width: b.width,
        depth: b.depth,
        escort: true,
    };
    let reach = |text, side, front, dimensions| Goal {
        text,
        waves: vec![],
        on_complete: None,
        kind: GoalKind::Reach(Place {
            position: bank.at(side, front),
            size: bank.size(dimensions),
        }),
    };
    let mut entry = reach(
        line("Enter the bank", "Войдите в банк"),
        0.,
        b.depth * 0.5 - 2.,
        [5., 3., 6.],
    );
    // The filter belongs to Queens. A bank elsewhere gets no implicit wave.
    if plan.spec.level == "gf2/queens" {
        entry.waves.push(Wave {
            filter: CARMINE.into(),
            call: None,
            posts: vec![
                bank.at(-2.5, b.depth * 0.5 + 1.),
                bank.at(2.5, b.depth * 0.5 + 1.),
            ],
        });
    }
    let spec = MissionSpec {
        id: "vault".into(),
        title: "Bank rescue".into(),
        level: plan.spec.level.clone(),
        checkpoint: None,
        stream: None,
        start: Start::Place(Place {
            position: bank.at(0., b.depth * 0.5 + 6.),
            size: [3., 3., 3.],
        }),
        routes: vec![],
        goals: vec![
            entry,
            reach(
                line(
                    "Free the hostage in the vault",
                    "Освободите заложника в хранилище",
                ),
                -(b.width * 0.5 + 2.) * 0.5,
                0.,
                [2.8, 3., 2.8],
            ),
            reach(
                line(
                    "Leave through the side exit and wait for the recruit",
                    "Выйдите через запасной выход и дождитесь бойца",
                ),
                b.width * 0.5 + 2.5,
                0.,
                [4., 3., 5.],
            ),
        ],
        rescue: Some(Rescue {
            house: String::new(),
            bank: Some(bank),
            base: "NPC_CRW_0001".into(),
        }),
        complete: Some(line("Rescue complete", "Спасение завершено")),
        reward: Reward {
            money: Some(5000),
            weapons: vec![],
        },
        fail: Some(Fail {
            text: line("Rescue failed", "Спасти бойца не удалось"),
            time_limit: Some(180.),
            signals: vec![],
        }),
        repeat: Repeat::Once,
        next: None,
        variable: None,
    };
    spec.validate()?;
    Ok(spec)
}

/// The player takes ownership or keeps it uninterrupted. The engine is
/// authoritative about ownership; the editor never transfers the venue.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BusinessTask {
    Capture,
    Defend,
}

/// Use the entrance in the city table. The position used for the map
/// icon can be dozens of metres above the ground.
pub fn business(
    site: &crate::npc::families::influence::Site,
    task: BusinessTask,
) -> Result<MissionSpec> {
    if site.starting_defense().is_none() {
        return Err(bad(
            "select a regular front or racket with a strategy record",
        ));
    }
    let position = site
        .entrance
        .ok_or_else(|| bad("no entrance for this venue"))?;
    let venue = site.id;
    let family = super::PLAYER_FAMILY.to_owned();
    let marker = Some(position);
    let (tag, text, kind) = match task {
        BusinessTask::Capture => (
            "capture",
            line("Take over the business", "Захватите заведение"),
            GoalKind::Own {
                venue,
                family,
                marker,
            },
        ),
        BusinessTask::Defend => (
            "defend",
            line(
                "Keep control until the timer ends",
                "Удерживайте заведение до конца отсчёта",
            ),
            GoalKind::Hold {
                venue,
                family,
                seconds: 60.,
                marker,
            },
        ),
    };
    let spec = MissionSpec {
        id: format!("{tag}_{venue}"),
        title: format!("{tag} · #{} {}", venue, site.name.unwrap_or("")),
        level: site.level.clone(),
        checkpoint: None,
        stream: None,
        start: Start::Place(Place::at(position)),
        goals: vec![Goal {
            kind,
            text,
            waves: vec![],
            on_complete: None,
        }],
        routes: vec![],
        rescue: None,
        complete: Some(line("Business secured", "Заведение под контролем")),
        reward: Reward::default(),
        fail: None,
        repeat: Repeat::Once,
        next: None,
        variable: None,
    };
    spec.validate()?;
    Ok(spec)
}
