//! Objects with their own identity, separate from a building's static mesh.
//! All positions here use the same local axes as building::Building::scene.
use super::{
    IDENTITY,
    building::{Building, Flight, Placement, solid, world},
    edit, place,
};
use crate::container::ustream::ResourceHeader;
use crate::create::{self, IdForm, guid_bytes};
use crate::game::{GameAssets, GameInstance, ResourceIndex};
use crate::hash::string_id;
use crate::logic_graph::LogicSchema;
use crate::resource::graph::{Graph, TYPE_GRAPH, compute_paths, graph_flags};
use crate::resource::hkx::collision::CollisionKind;
use crate::resource::mesh_build::PartGeometry;
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::scene::{Scene, SceneMaterial, ScenePart};
use crate::workspace::{NewResourceEdit, StorageChoice, Workspace};
use crate::{Error, Result, identity};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Leaf {
    #[default]
    None,
    Closed,
    Locked,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Entrance {
    pub leaf: Leaf,
    /// Repeated unlock and open on approach. Ignored for an empty doorway.
    pub trigger: bool,
    pub navigation: bool,
}

fn panel(b: &Building) -> Scene {
    let mut geometry = PartGeometry {
        name: "panel".into(),
        ..Default::default()
    };
    let x = b.door * 0.5;
    solid(&mut geometry, [-x, 0., -0.05], [x, 2.4, 0.05], 0.);
    Scene {
        name: "panel".into(),
        parts: vec![ScenePart {
            name: "panel".into(),
            object: "panel".into(),
            material: Some(0),
            geometry,
        }],
        materials: vec![SceneMaterial {
            name: b.slab_material.trim().into(),
            ..Default::default()
        }],
        ..Default::default()
    }
}

// Type 2 sliding gates of the PC game (venue_139, venue_142 and
// venue_101) use this one-state ModelPart + CollisionHavok4Part. The
// collision is a fixed MOPP in the file, the Door component moves it in
// game. Don't inherit a terrain collision layer from the building shell.
const SLIDING_GATE: u32 = 0x7108_f215;
const CONTACT: u32 = 0xdf0a_26e8;
const DOOR_BODY: u32 = 0xbaa0_3366;

fn gate_sample(index: &ResourceIndex, fallback: super::Location) -> super::Location {
    if let Some(e) = index
        .entries
        .iter()
        .find(|e| e.header.type_id == super::TYPE_METAMODEL && e.header.ids[3] == SLIDING_GATE)
    {
        return super::Location {
            stream: e.stream as usize,
            resource: e.resource as usize,
        };
    }
    fallback
}

/// Common packet values of all 148 Door and CSADoor objects in the PC
/// high/venue_* streams. Keep the two physical packets independent of
/// lock state, message wiring and the chosen width.
fn door_body(group: &mut SimGroup, n: usize) -> Result<()> {
    use Value::{Float, Int};
    for (class, field, value) in [
        (CONTACT, 1, Float(1.)),
        (CONTACT, 2, Float(1.)),
        (CONTACT, 8, Float(-20.)),
        (CONTACT, 9, Float(-20.)),
        (CONTACT, 10, Float(-20.)),
        (DOOR_BODY, 0, Int(1)),
        (DOOR_BODY, 2, Int(3)),
        (DOOR_BODY, 8, Float(0.049_999_997)),
        (DOOR_BODY, 10, Float(10.)),
        (DOOR_BODY, 14, Float(0.5)),
        (DOOR_BODY, 15, Float(0.5)),
    ] {
        group.set_class_attr(n, class, field, Some(value))?;
    }
    Ok(())
}

/// A door, its two control inputs for each operation and, optionally, a
/// player trigger. The activation box straddles the wall, so a player
/// coming downstairs isn't locked inside. No dependency on an interior
/// stream or on locks owned by an unrelated venue.
pub(super) fn add_objects(
    group: &mut SimGroup,
    b: &Building,
    frame: &super::RowMatrix,
    model: u32,
    house: Guid,
    mut guid: impl FnMut(&SimGroup, &str) -> Guid,
) -> Result<()> {
    use Value::{Float, Int, String as Text};
    let msg = |what: &str| Text(format!("dt_{house}_{what}"));
    let mut object =
        |class: &str, scale: Option<[f32; 3]>, attrs: Vec<(&str, u16, Value)>| -> Result<()> {
            let id = string_id(class);
            let layout = LogicSchema::gf2()
                .layout(id)
                .ok_or_else(|| Error::InvalidArgument(format!("missing layout for {class}")))?;
            let key = guid(group, class);
            let n = group.push_object(id, key, layout)?;
            if let Some(scale) = scale {
                let mut matrix = IDENTITY;
                for k in 0..3 {
                    matrix[k][k] = scale[k];
                }
                // Slide along the outside face, without starting inside a wall.
                matrix[3] = [
                    0.,
                    if class == "Door" { 0.05 } else { 1.24 },
                    -b.depth * 0.5 - 0.09,
                    1.,
                ];
                group.set_transform(n, super::compose(&matrix, frame))?;
                for k in [2, 3] {
                    group.set_class_attr(n, string_id("CSystemCommands"), k, Some(Int(1)))?;
                }
            }
            if class == "Door" {
                group.set_model(n, Some(model))?;
                door_body(group, n)?;
            }
            for (packet, k, v) in attrs {
                group.set_class_attr(n, string_id(packet), k, Some(v))?;
            }
            Ok(())
        };
    let flags = 0x80
        | match b.access.leaf {
            Leaf::None => return Ok(()),
            Leaf::Locked => 1,
            Leaf::Open => 0x400,
            Leaf::Closed => 0,
        };
    object(
        "Door",
        Some([1.; 3]),
        vec![
            ("Door", 0, Float(-1.)),
            ("Door", 1, Float(120.)),
            ("Door", 2, Float(0.2)),
            ("Door", 3, Float(0.2)),
            ("Door", 5, Float(90.)),
            ("Door", 6, Float(90.)),
            ("Door", 7, Float(b.door + 0.1)),
            ("Door", 8, Int(flags)),
            ("Door", 9, Int(0)),
            ("Door", 10, Int(2)),
            ("Door", 11, msg("open")),
            ("Door", 13, msg("close")),
            ("Door", 14, msg("lock")),
            ("Door", 15, msg("unlock")),
        ],
    )?;
    if b.access.trigger {
        object(
            "TriggerBox",
            Some([b.door + 0.6, 2.4, 4.]),
            vec![
                ("TriggerBase", 4, msg("approach")),
                ("TriggerBase", 6, Int(-1)),
                ("TriggerBase", 8, Int(1)),
                ("TriggerBase", 10, Float(1.)),
                ("TriggerFilter", 0, Int(6)),
            ],
        )?;
        object(
            "MultiManager",
            None,
            vec![
                ("MultiManager", 0, msg("approach")),
                ("MultiManager", 1, Int(-1)),
                ("MultiManager", 3, msg("unlock")),
                ("MultiManager", 4, Float(0.)),
                ("MultiManager", 5, msg("open")),
                ("MultiManager", 6, Float(0.2)),
            ],
        )?;
    }
    Ok(())
}

/// A connected, bidirectional graph through the actual openings, starting
/// *inside* the entrance. Never guess a link to a city node through a wall
/// or a locked door. Every change of direction is an explicit node.
pub fn route(b: &Building, origin: [f32; 3], guid: Guid) -> Result<Graph> {
    let mut frame = IDENTITY;
    frame[3][..3].copy_from_slice(&origin);
    route_at(b, &frame, guid)
}

fn route_at(b: &Building, frame: &super::RowMatrix, guid: Guid) -> Result<Graph> {
    if !b.valid() {
        return Err(Error::InvalidArgument("invalid building recipe".into()));
    }
    let mut g = Graph::new(guid, graph_flags::GROUND_PATHING | graph_flags::PED);
    g.precomputed_paths = None;
    let mut line = |start: Option<usize>, p: [f32; 3]| -> Result<usize> {
        let at = world(frame, p);
        let end = g.add_node(at, 0.45)? as usize;
        if let Some(start) = start {
            g.add_link(start, end, 0)?;
            g.add_link(end, start, 0)?;
        }
        Ok(end)
    };
    let z = b.depth * 0.5;
    let landing = b.width * 0.5 - 1.4;
    let run = b.width - 5.6;
    let top = b.storeys - 1 + u8::from(b.roof_access);
    let porch = if b.vault {
        Some(line(None, [0., 0.04, -z - 1.])?)
    } else {
        None
    };
    let mut last = line(porch, [0., 0.04, -z + 0.9])?;
    for floor in 0..=top {
        let y = 0.04 + floor as f32 * b.height;
        if floor == 0 {
            last = line(Some(last), [0., y, 0.])?;
            if b.vault {
                let x = b.width * 0.5;
                let inner = line(Some(last), [-1., y, 0.])?;
                line(Some(inner), [-(x + 2.) * 0.5, y, 0.])?;
                let side = line(Some(last), [x - 1., y, 0.])?;
                let exit = line(Some(side), [x + 1., y, 0.])?;
                line(Some(exit), [x + 1., y, -z - 1.])?;
            }
        } else {
            last = line(Some(last), [landing, y, z + 1.2])?;
            last = line(Some(last), [landing, y, z - 1.5])?;
        }
        last = line(Some(last), [0., y, z - 1.5])?;
        if floor != 0 {
            line(Some(last), [0., y, 0.])?;
        }
        if floor < top {
            last = line(Some(last), [-landing, y, z - 1.5])?;
            last = line(Some(last), [-landing, y, z + 1.2])?;
            last = line(Some(last), [-run * 0.5, y, z + 1.2])?;
            let steps = match b.flight {
                Flight::Ramp => 1,
                Flight::Stairs => (b.height / 0.18).ceil() as usize,
            };
            for step in 0..steps {
                let t = if b.flight == Flight::Ramp {
                    1.
                } else {
                    (step as f32 + 0.5) / steps as f32
                };
                last = line(
                    Some(last),
                    [
                        run * (t - 0.5),
                        y + b.height * (step + 1) as f32 / steps as f32,
                        z + 1.2,
                    ],
                )?;
            }
        }
    }
    g.precomputed_paths = compute_paths(&g);
    if let Some(problem) = g.problems().first() {
        return Err(Error::InvalidArgument(problem.to_string()));
    }
    Ok(g)
}

/// Called inside the shell placement transaction. The new door gets its
/// own model and MOPP collision, independent of the static shell.
#[allow(clippy::too_many_arguments)]
pub fn install(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    b: &Building,
    position: [f32; 3],
    placed: &place::Placed,
    sample: &place::Sample,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<()> {
    if placed.group != sample.group || !b.valid() || !position.iter().all(|v| v.is_finite()) {
        return Err(Error::InvalidArgument("invalid building placement".into()));
    }
    install_at(
        game,
        index,
        ws,
        b,
        &Placement::unturned(placed, position),
        sample.template,
        taken,
    )
}

pub(super) fn install_at(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    b: &Building,
    placed: &Placement,
    template: super::Location,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<()> {
    let stream = edit::group_stream(game, ws, &placed.group)?;
    if b.access.leaf != Leaf::None {
        let mut assets = GameAssets::new(Arc::new(game.clone()), index);
        let gate = gate_sample(index, template);
        let mut plan = crate::import::model::plan(
            game,
            ws,
            index,
            &mut assets,
            gate.stream,
            gate.resource,
            &panel(b),
            &crate::import::model::ImportOptions {
                new_name: Some(format!("door_{:08x}", placed.model)),
                collision: Some(CollisionKind::Mesh),
                ..Default::default()
            },
        )?;
        plan.put_into(game, ws, &stream)?;
        let model = place::new_model(&plan)
            .filter(|_| plan.summary.collision.is_some())
            .ok_or_else(|| {
                Error::InvalidArgument("the door needs its own model and collision".into())
            })?;
        plan.commit(ws, game)?;
        let mut group = edit::current_group_at(game, ws, &placed.group)?;
        add_objects(
            &mut group,
            b,
            &placed.matrix,
            model,
            placed.guid,
            |g, name| edit::new_guid(ws, g, &format!("{}/{name}", placed.guid), taken),
        )?;
        edit::set_group(game, ws, &placed.group, &group, "Add entrance")?;
    }
    if b.access.navigation {
        let defaults = create::type_defaults(TYPE_GRAPH);
        let seed = identity::seed(ws, &format!("{stream}:building:{}", placed.guid));
        let header = ResourceHeader {
            mem_policy: defaults.mem_policy,
            alignment: defaults.alignment,
            type_id: TYPE_GRAPH,
            ids: ws
                .used_ids(index)
                .new_ids(IdForm::Guid, TYPE_GRAPH, &[0; 4], &seed),
            data_size: 0,
        };
        let graph = route_at(b, &placed.matrix, Guid(guid_bytes(&header.ids)))?;
        ws.change_resources(
            game,
            "Add indoor navigation",
            &[],
            &[NewResourceEdit {
                stream,
                header,
                data: graph.to_bytes()?,
                storage: StorageChoice::Raw,
                before: None,
            }],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::npc;

    #[test]
    fn building_door_trigger_unlocks_before_open_and_messages_do_not_leak() {
        let mut group = SimGroup::empty();
        for n in 1..=2 {
            let b = Building {
                access: Entrance {
                    leaf: Leaf::Locked,
                    trigger: true,
                    navigation: true,
                },
                ..Default::default()
            };
            add_objects(&mut group, &b, &IDENTITY, 0x1234, Guid([n; 16]), |g, _| {
                let mut id = *b"door0000DOCTORTK";
                id[0] = 20 + g.objects.len() as u8;
                Guid(id)
            })
            .unwrap();
        }
        let group = SimGroup::parse(&group.encode()).unwrap();
        let msg =
            |n: usize, c: &str, k| npc::string(&group, &group.objects[n], string_id(c), k).unwrap();
        for n in [0, 3] {
            let door = &group.objects[n];
            assert_eq!(group.model(door), Some(0x1234));
            assert_eq!(npc::word(&group, door, DOOR_BODY, 0), Some(1));
            assert_eq!(npc::word(&group, door, DOOR_BODY, 2), Some(3));
            assert_eq!(group.attr(door, DOOR_BODY, 10), Some(&Value::Float(10.)));
            assert_eq!(group.attr(door, CONTACT, 9), Some(&Value::Float(-20.)));
            assert_eq!(
                group.attr(door, string_id("Door"), 1),
                Some(&Value::Float(120.))
            );
            assert_eq!(npc::word(&group, door, string_id("Door"), 8), Some(0x81));
            assert_eq!(msg(n + 1, "TriggerBase", 4), msg(n + 2, "MultiManager", 0));
            assert_eq!(msg(n, "Door", 15), msg(n + 2, "MultiManager", 3));
            assert_eq!(msg(n, "Door", 11), msg(n + 2, "MultiManager", 5));
            assert_eq!(
                group.attr(&group.objects[n + 2], string_id("MultiManager"), 6),
                Some(&Value::Float(0.2))
            );
        }
        assert_ne!(msg(0, "Door", 11), msg(3, "Door", 11));
    }

    #[test]
    fn building_routes_connect_every_floor_in_both_directions() {
        for mut b in [
            Building::default(),
            Building::lookout(),
            Building::warehouse(),
        ] {
            for storeys in [1, 4] {
                b.storeys = storeys;
                let origin = [-45., 4., 8.];
                let g = route(&b, origin, Guid([3; 16])).unwrap();
                let g = Graph::parse(&g.to_bytes().unwrap()).unwrap();
                assert!(g.problems().is_empty());
                let mut seen = vec![false; g.nodes.len()];
                let mut pending = vec![0];
                while let Some(n) = pending.pop() {
                    if std::mem::replace(&mut seen[n], true) {
                        continue;
                    }
                    for link in &g.nodes[n].links {
                        let j = link.to as usize;
                        assert!(g.nodes[j].links.iter().any(|l| l.to as usize == n));
                        pending.push(j);
                    }
                }
                assert!(seen.into_iter().all(|v| v));
                for level in 0..b.storeys + u8::from(b.roof_access) {
                    let y = 4.04 + b.height * level as f32;
                    assert!(g.nodes.iter().any(|n| n.position[0] == origin[0]
                        && n.position[2] == origin[2]
                        && (n.position[1] - y).abs() < 0.001));
                }
            }
        }
    }
}
