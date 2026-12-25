//! Can the player talk to a character who stands here?
//!
//! The game keeps the actions the player can do as bits of one word
//! (`Player + 0x2748`) and shows the prompt of the lowest one only
//! (`0x007E0710`, `0x0090BDC0`). Talking is bit `0x1000`, so any action
//! before it takes its place. One of them has no prompt at all: bit `4` is
//! set (`0x007E1DD0`) while an armoured car the player may not drive yet
//! stands within the square root of 50 metres of him. Such cars wait for
//! the chop shop monopoly at nineteen places of the game, and nobody next to
//! them can be talked to (`docs/analysis/new-characters.md` §8).

use serde::Serialize;

use super::{class, global_groups, guid, string, word};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::level::edit::{self, GroupAt};
use crate::level::{Location, TYPE_SIMGROUP, world_grid};
use crate::resource::simgroup::{Guid, Object, SimGroup};
use crate::workspace::Workspace;

/// How near the player must be to a character to talk to him (`0x00D6EA84`).
pub const TALK_REACH: f32 = 1.75;
/// How near to such a car the player cannot talk to anybody: the square root
/// of `0x00D6F9B0`.
pub const CAR_REACH: f32 = 7.071_068;

/// A car that takes the place of the talk prompt.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Obstacle {
    /// Stream of the object that puts the car there.
    pub stream: String,
    /// Its car definition.
    pub car: String,
    pub position: [f32; 3],
    /// From the character, metres.
    pub distance: f32,
}

impl Obstacle {
    /// Nobody can talk to the character from any side.
    pub fn everywhere(&self) -> bool {
        self.distance + TALK_REACH <= CAR_REACH
    }

    /// How far from the car he has to stand.
    pub fn needed() -> f32 {
        CAR_REACH + TALK_REACH
    }

    pub fn text(&self) -> String {
        let [x, _, z] = self.position;
        let what = if self.everywhere() {
            "he cannot be talked to"
        } else {
            "he can be talked to from the far side only"
        };
        format!(
            "{what}: the locked armoured car `{}` of {} stands {:.1} m away at ({x:.1}, {z:.1}), and \
             next to it the game offers no talk; put him {:.0} m or more from it",
            self.car,
            self.stream,
            self.distance,
            Self::needed().ceil()
        )
    }
}

/// The definitions of cars the player finds locked: armoured
/// (`VehicleDamageComponent` 17) and not his to drive (`WhiteboxCar` 55).
fn locked_cars(groups: &[(Location, SimGroup)]) -> Vec<(Guid, String)> {
    let is_locked = |g: &SimGroup, o: &Object| {
        word(g, o, class::CAR_DAMAGE, 17).is_some_and(|v| v != 0)
            && word(g, o, class::CAR_BODY, 55).is_none_or(|v| v == 0)
    };
    groups
        .iter()
        .flat_map(|(_, g)| g.objects.iter().map(move |o| (g, o)))
        .filter(|(g, o)| o.class == class::CAR && is_locked(g, o))
        .map(|(g, o)| {
            let name = string(g, o, class::CAR_BODY, 85);
            (
                o.guid,
                name.map_or_else(|| o.guid.to_string(), str::to_owned),
            )
        })
        .collect()
}

/// The cars near `position` in `stream` that keep the player from talking to
/// a character there, the nearest first.
pub fn obstacles(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    stream: &str,
    position: [f32; 3],
) -> Result<Vec<Obstacle>> {
    let locked = locked_cars(&global_groups(game, ws)?);
    if locked.is_empty() {
        return Ok(Vec::new());
    }
    let zones = near_zones(game, index, ws, stream, position);
    let mut groups: Vec<GroupAt> = index
        .entries
        .iter()
        .filter(|e| e.header.type_id == TYPE_SIMGROUP && zones.contains(&(e.stream as usize)))
        .map(|e| {
            GroupAt::Game(Location {
                stream: e.stream as usize,
                resource: e.resource as usize,
            })
        })
        .collect();
    groups.extend(
        ws.changes()
            .filter(|c| c.is_added() && c.key.type_id == TYPE_SIMGROUP)
            .map(|c| GroupAt::Added(c.key.clone())),
    );
    let mut out = Vec::new();
    for at in &groups {
        let g = edit::current_group_at(game, ws, at)?;
        for o in &g.objects {
            let car = guid(&g, o, class::FUNC_SPAWN, 2);
            let Some((_, name)) = locked.iter().find(|(c, _)| Some(*c) == car) else {
                continue;
            };
            let Some(m) = g.transform(o) else { continue };
            let place = [m[3][0], m[3][1], m[3][2]];
            let distance = (0..3)
                .map(|k| (place[k] - position[k]).powi(2))
                .sum::<f32>()
                .sqrt();
            if distance < Obstacle::needed() {
                out.push(Obstacle {
                    stream: edit::group_stream(game, ws, at)?,
                    car: name.clone(),
                    position: place,
                    distance,
                });
            }
        }
    }
    out.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    Ok(out)
}

/// `stream` and the zones of its level whose cell of the world grid holds
/// the point or is near it.
pub(crate) fn near_zones(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    stream: &str,
    position: [f32; 3],
) -> Vec<usize> {
    const NEAR: f32 = 15.0;
    const MOST: usize = 40;
    let has_group = |s: usize| {
        index
            .entries
            .iter()
            .any(|e| e.stream as usize == s && e.header.type_id == TYPE_SIMGROUP)
    };
    let mut out: Vec<usize> = game
        .find_stream(stream)
        .filter(|&s| has_group(s))
        .into_iter()
        .collect();
    let level: Vec<&str> = stream.split('/').take(2).collect();
    let level = level.join("/");
    let Ok(grids) = world_grid::level_grids(game, ws, &level) else {
        return out;
    };
    let by_hash = world_grid::stream_names(game, ws).unwrap_or_default();
    for cell in grids.iter().flat_map(|g| &g.grid.cells) {
        let inside = (0..3).step_by(2).all(|k| {
            position[k] >= cell.box_min[k] - NEAR && position[k] <= cell.box_max[k] + NEAR
        });
        if !inside {
            continue;
        }
        let Some(stream) = by_hash
            .get(&cell.stream_hash.0)
            .and_then(|n| game.find_stream(n))
        else {
            continue;
        };
        if out.len() < MOST && !out.contains(&stream) && has_group(stream) {
            out.push(stream);
        }
    }
    out
}
