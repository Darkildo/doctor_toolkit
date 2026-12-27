//! Is a district complete: what of it is there and fits together.

use std::sync::Arc;

use serde::Serialize;

use super::{STREET, bad};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::level::reach::check::LevelPeople;
use crate::level::{TYPE_METAMODEL, TYPE_SIMGROUP, world_grid};
use crate::npc::{CheckItem, Status};
use crate::resource::graph::{Graph, TYPE_GRAPH, graph_flags};
use crate::resource::hkx::{TYPE_HKX, physics::Physics};
use crate::resource::metamodel::{MetaModel, PropValue};
use crate::resource::simgroup::SimGroup;
use crate::workspace::Workspace;
use crate::workspace::key::normalize_stream;

/// How far a node may be from the edge of the land, and from its heights.
const SLACK: f32 = 0.1;
/// Land of the city this close under the new one, or above it, overlaps with
/// it; the bed of the sea is deeper.
const CLOSE: f32 = 2.0;
/// Land of the city this close to the height of the new one meets it: a pier
/// begins on the shore, and the shore is not a line of the map.
const STEP: f32 = 0.5;

/// What [`check`] found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DistrictChecked {
    pub stream: String,
    /// No item is a problem.
    pub ok: bool,
    /// `zone`, `land`, `roads`, `people`, `way`, `place`.
    pub items: Vec<CheckItem>,
}

/// The resources of a type in a stream as the workspace has them.
fn data(game: &GameInstance, ws: &Workspace, stream: &str, kind: u32) -> Result<Vec<Vec<u8>>> {
    if ws.new_stream(stream).is_some() {
        return ws
            .new_stream_resources(stream)
            .into_iter()
            .filter(|c| c.key.type_id == kind)
            .map(|c| {
                ws.data(&c.key)?
                    .ok_or_else(|| bad(format!("{} has no data in the workspace", c.key)))
            })
            .collect();
    }
    let at = game
        .find_stream(stream)
        .ok_or_else(|| bad(format!("no stream {stream}")))?;
    let file = game.open_stream(at)?;
    let list = file.layout().resources.iter().enumerate();
    list.filter(|(_, r)| r.header.type_id == kind)
        .map(|(i, _)| ws.current_data(game, at, i))
        .collect()
}

/// Looks at the district in `stream` as the workspace has it. With `place`
/// also at the land of the city under it (the zones there are read).
pub fn check(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    stream: &str,
    place: bool,
) -> Result<DistrictChecked> {
    let stream = normalize_stream(stream.trim());
    let level = stream.split('/').take(2).collect::<Vec<_>>().join("/");
    let mut items = Vec::new();
    let mut say = |what, status, text: String| items.push(CheckItem { what, status, text });

    let groups = data(game, ws, &stream, TYPE_SIMGROUP)?;
    let hash = world_grid::stream_hash(game, ws, &stream)?;
    let cell = world_grid::level_grids(game, ws, &level)?
        .into_iter()
        .flat_map(|g| g.grid.cells)
        .find(|c| c.stream_hash.0 == hash);
    match &cell {
        Some(c) => say(
            "zone",
            Status::Ok,
            format!(
                "a cell of the {} grid of {level}",
                world_grid::lod_name(c.lod_mask)
            ),
        ),
        None => say(
            "zone",
            Status::Problem,
            format!(
                "no cell of the world grid of {level} loads {stream}: add one (world-grid add)"
            ),
        ),
    }

    // The land: a shown metamodel with collision of the ground.
    let mut shown = Vec::new();
    for g in &groups {
        let g = SimGroup::parse(g)?;
        shown.extend(g.objects.iter().filter_map(|o| g.model(o)));
    }
    let mut models = 0;
    let mut layer = false;
    for m in data(game, ws, &stream, TYPE_METAMODEL)? {
        let m = MetaModel::parse(&m)?;
        if shown.contains(&m.ids[3]) {
            models += 1;
            layer |= is_ground(&m);
        }
    }
    let mut street = false;
    for h in data(game, ws, &stream, TYPE_HKX)? {
        let h = Physics::parse(&h)?;
        let mut materials = h.materials.iter().flatten().flatten();
        street |= materials.any(|m| m.words[..2] == STREET.words[..2]);
    }
    let bounds = cell.as_ref().filter(|c| c.has_box()).map(|c| {
        let corner = |v: [f32; 4]| [v[0], v[1], v[2]];
        (corner(c.box_min), corner(c.box_max))
    });
    let (status, text) = match (models, layer, street) {
        (0, ..) => (
            Status::Problem,
            "no object of the district shows a model of its stream".to_owned(),
        ),
        (_, false, _) => (
            Status::Problem,
            "no model has the collision of the ground (`collisionLayer` = 1): people walk on it, \
             cars do not appear"
                .to_owned(),
        ),
        (_, _, false) => (
            Status::Problem,
            "the collision has not the material of a street (surface 18): cars sink into it"
                .to_owned(),
        ),
        _ => (
            Status::Ok,
            format!("{models} model(s) with the collision of the ground"),
        ),
    };
    say("land", status, text);

    let (mut cars, mut people, mut ways) = (0, 0, 0);
    let mut ground: Vec<[f32; 3]> = Vec::new();
    let mut trouble = Vec::new();
    for g in data(game, ws, &stream, TYPE_GRAPH)? {
        let g = Graph::parse(&g)?;
        trouble.extend(g.problems());
        if ws.new_stream(&stream).is_some()
            && g.flags & (graph_flags::VEHICULAR | graph_flags::PED) != 0
        {
            let kind = if g.flags & graph_flags::VEHICULAR != 0 {
                "roads"
            } else {
                "pavements"
            };
            match super::connections::verify(game, index, ws, &level, &g) {
                Err(e) => trouble.push(e.to_string()),
                Ok(edges) if edges.is_empty() => say(
                    "connections",
                    Status::Ok,
                    format!("{kind}: local only, no links to the city"),
                ),
                Ok(edges) => {
                    if let Some(warning) = super::connections::traffic_warning(&edges) {
                        say("traffic", Status::Ok, warning);
                    }
                    say(
                        "connections",
                        Status::Ok,
                        format!(
                            "{kind}: {} two-way city link(s). {}",
                            edges.len(),
                            super::connections::coverage(&g)
                        ),
                    )
                }
            }
        }
        if let Some((min, max)) = bounds {
            let out = |p: &[f32; 3]| {
                [0, 2]
                    .iter()
                    .any(|&k| p[k] < min[k] - SLACK || p[k] > max[k] + SLACK)
            };
            let n = g.nodes.iter().filter(|n| out(&n.position)).count();
            if n > 0 {
                trouble.push(format!(
                    "{n} node(s) of the graph {} are off the zone",
                    g.guid
                ));
            }
        }
        if g.flags & graph_flags::VEHICULAR != 0 {
            cars += g.nodes.len();
        } else if g.flags & graph_flags::PED != 0 {
            people += g.nodes.len();
        } else if g.flags & graph_flags::GROUND_PATHING != 0 {
            ways += g.nodes.len();
            ground.extend(g.nodes.iter().map(|n| n.position));
        }
    }
    if !trouble.is_empty() {
        say("graphs", Status::Problem, trouble.join("; "));
    }
    say(
        "roads",
        Status::Ok,
        match cars {
            0 => "no roads: no traffic".to_owned(),
            n => format!("{n} nodes for cars"),
        },
    );
    say(
        "people",
        if ways == 0 {
            Status::Problem
        } else {
            Status::Ok
        },
        match (people, ways) {
            (_, 0) => "no graph of the ground: nobody finds his way here".to_owned(),
            (0, n) => format!("no pavements: no passers-by; {n} nodes of open ground"),
            (p, n) => format!("{p} nodes of pavements, {n} of open ground"),
        },
    );

    // Whether people of the city come here on foot.
    if place && let Some(&at) = ground.first() {
        let city = LevelPeople::load(game, index, Some(ws), &level)?;
        let joined = city
            .nets
            .near(at, 1.0)
            .first()
            .is_some_and(|n| city.nets.part_size(n.node) > ways);
        say(
            "way",
            Status::Ok,
            if joined {
                "the sampled open ground joins a larger walking network".to_owned()
            } else {
                "the sampled open ground has no route into a larger network. Pavement links are checked separately."
                    .to_owned()
            },
        );
    }

    if place && let Some((min, max)) = bounds {
        let mut under: Vec<f32> = Vec::new();
        let mut joined: Vec<f32> = Vec::new();
        let mut why = None;
        let looked = samples(&ground, min, max);
        for at in &looked {
            let from = [at[0], max[1], at[2]];
            match crate::npc::check::city_ground(game, index, ws, &level, from, &stream) {
                Ok(Some(height)) if (height - at[1]).abs() <= STEP => joined.push(height),
                Ok(Some(height)) if height > at[1] - CLOSE => under.push(height),
                Ok(_) => {}
                Err(e) => why = Some(e),
            }
        }
        // Its edge may lie on the shore, not the most of it.
        if joined.len() * 2 > looked.len() {
            under.append(&mut joined);
        }
        let high = under.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let (status, text) = if !under.is_empty() {
            (
                Status::Problem,
                format!("land of the city is there already, up to {high:.1} m: the two overlap"),
            )
        } else if !joined.is_empty() {
            (Status::Ok, "it meets the land of the city".to_owned())
        } else if let Some(why) = why {
            (Status::Ok, format!("no land of the city there ({why})"))
        } else {
            (Status::Ok, "no land of the city there".to_owned())
        };
        say("place", status, text);
    }
    Ok(DistrictChecked {
        stream,
        ok: items.iter().all(|i| i.status != Status::Problem),
        items,
    })
}

/// Where to look for the city under the new land: the nodes of its ground
/// nearest the middle, the corners and the sides of its frame. The frame
/// itself may lie over the city where the land does not (a pier with a
/// narrow way to it).
fn samples(ground: &[[f32; 3]], min: [f32; 3], max: [f32; 3]) -> Vec<[f32; 3]> {
    let steps = [0.0, 0.5, 1.0];
    let mut out: Vec<[f32; 3]> = Vec::new();
    for at in steps.iter().flat_map(|&i| steps.map(|k| (i, k))) {
        let x = min[0] + (max[0] - min[0]) * at.0;
        let z = min[2] + (max[2] - min[2]) * at.1;
        let far = |p: &[f32; 3]| (p[0] - x).hypot(p[2] - z);
        if let Some(near) = ground.iter().min_by(|a, b| far(a).total_cmp(&far(b)))
            && !out.contains(near)
        {
            out.push(*near);
        }
    }
    out
}

/// Whether a part has the collision of the ground: layer 1.
fn is_ground(m: &MetaModel) -> bool {
    let of = |p: &crate::resource::metamodel::Part| {
        p.properties
            .iter()
            .filter_map(|&k| m.properties.get(k))
            .any(|p| p.name == "collisionLayer" && p.value == PropValue::Int(1))
    };
    m.parts.iter().any(of)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_city_is_looked_for_under_the_land_not_under_its_frame() {
        // A pier with a narrow way to it: a corner of the frame has no land.
        let way = (0..4).map(|x| [x as f32 * 6.0, 7.7, 30.0]);
        let pier = (0..36).map(|i| [30.0 + (i % 6) as f32 * 6.0, 7.7, (i / 6) as f32 * 12.0]);
        let ground: Vec<[f32; 3]> = way.chain(pier).collect();
        let found = samples(&ground, [0.0, 7.7, 0.0], [60.0, 7.7, 60.0]);
        assert!(found.iter().all(|p| ground.contains(p)));
        assert!(
            found.contains(&[0.0, 7.7, 30.0]),
            "the end of the way: {found:?}"
        );
        assert!(found.contains(&[60.0, 7.7, 60.0]));
        assert!(samples(&[], [0.0; 3], [1.0; 3]).is_empty());
    }
}
