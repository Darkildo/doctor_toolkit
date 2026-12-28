//! Several objects in one undoable operation: what a multiple selection of
//! the level view does (move, duplicate, delete), for every surface.
//!
//! Each function records the single edits of [`super::edit`] and joins
//! them ([`edit::as_one`]), so that one undo takes the whole action back.

use std::collections::{HashMap, HashSet};

use crate::game::{GameInstance, ResourceIndex, ancestors};
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::workspace::Workspace;
use crate::{Error, Result};

use super::edit::{self, GroupAt, ModelChoice};
use super::{Location, RowMatrix, TYPE_METAMODEL, compat};

/// An object: its SimGroup and its number there.
pub type ObjectAt = (GroupAt, usize);

fn check_distinct(objects: &[ObjectAt]) -> Result<()> {
    for (i, a) in objects.iter().enumerate() {
        if objects[..i].contains(a) {
            return Err(Error::InvalidArgument(format!(
                "object {} is named twice",
                a.1
            )));
        }
    }
    Ok(())
}

/// Gives each object its new world matrix: one undoable operation. Returns
/// how many objects changed.
pub fn transform_many(
    game: &GameInstance,
    ws: &mut Workspace,
    objects: &[(GroupAt, usize, RowMatrix)],
) -> Result<usize> {
    edit::as_one(
        ws,
        |ws| {
            let mut changed = 0;
            for (at, object, matrix) in objects {
                changed += edit::set_transform_at(game, ws, at, *object, *matrix)? as usize;
            }
            Ok(changed)
        },
        |changed| format!("Move {changed} objects"),
    )
}

/// Copies each object, the copies moved by `offset`: one undoable
/// operation. Returns the copies with their GUIDs, in the order of `objects`.
pub fn duplicate_many(
    game: &GameInstance,
    ws: &mut Workspace,
    objects: &[ObjectAt],
    offset: [f32; 3],
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Vec<(GroupAt, usize, Guid)>> {
    check_distinct(objects)?;
    edit::as_one(
        ws,
        |ws| {
            let mut copies = Vec::new();
            for (at, object) in objects {
                let (copy, guid) = edit::duplicate_at(game, ws, at, *object, offset, taken)?;
                copies.push((at.clone(), copy, guid));
            }
            let made: Vec<ObjectAt> = copies.iter().map(|(at, o, _)| (at.clone(), *o)).collect();
            own_entrances(game, ws, objects, &made)?;
            Ok(copies)
        },
        |_| format!("Duplicate {} objects", objects.len()),
    )
}

/// Gives the doors of the houses among `copies` messages of their own: a
/// door of the constructor hears messages named after its house, and those
/// of a plain copy would open the original too. `copies` are of `objects`,
/// in their order. Returns how many attributes changed.
pub fn own_entrances(
    game: &GameInstance,
    ws: &mut Workspace,
    objects: &[ObjectAt],
    copies: &[ObjectAt],
) -> Result<usize> {
    let mut groups: HashMap<&GroupAt, SimGroup> = HashMap::new();
    for (at, _) in objects.iter().chain(copies) {
        if !groups.contains_key(at) {
            groups.insert(at, edit::current_group_at(game, ws, at)?);
        }
    }
    let guid = |(at, o): &ObjectAt| groups[at].objects.get(*o).map(|o| o.guid);
    let map: HashMap<Guid, Guid> = objects
        .iter()
        .zip(copies)
        .filter_map(|(old, new)| Some((guid(old)?, guid(new)?)))
        .collect();
    let mut by_group: Vec<(&GroupAt, Vec<usize>)> = Vec::new();
    for (at, o) in copies {
        match by_group.iter_mut().find(|(g, _)| *g == at) {
            Some((_, list)) => list.push(*o),
            None => by_group.push((at, vec![*o])),
        }
    }
    let mut changed = 0;
    for (at, list) in by_group {
        let g = groups.get_mut(at).expect("read above");
        let here = super::templates::rebind_entrances(g, &list, &map)?;
        if here > 0 {
            edit::set_group(game, ws, at, g, "Own doors of the copies")?;
        }
        changed += here;
    }
    Ok(changed)
}

/// A changed attribute: the slot of its packet, the class of the packet,
/// the attribute and its new value.
type AttrChange = (usize, u32, u16, Option<Value>);

/// The attributes of `object` that differ between two states of its
/// SimGroup, without the matrix: objects keep their own places.
fn changed_attrs(before: &SimGroup, after: &SimGroup, object: usize) -> Vec<AttrChange> {
    let packets = |g: &SimGroup| -> Vec<(u32, HashMap<u16, Value>)> {
        let Some(o) = g.objects.get(object) else {
            return Vec::new();
        };
        g.object_packets(o)
            .map(|p| {
                let attrs = p.attrs.iter().map(|a| (a.index, a.value.clone()));
                (p.class.0, attrs.collect())
            })
            .collect()
    };
    let (old, new) = (packets(before), packets(after));
    let mut out = Vec::new();
    for (slot, ((class, was), (new_class, is))) in old.iter().zip(&new).enumerate() {
        if class != new_class {
            continue;
        }
        let mut indices: Vec<u16> = was.keys().chain(is.keys()).copied().collect();
        indices.sort_unstable();
        indices.dedup();
        for index in indices {
            let (a, b) = (was.get(&index), is.get(&index));
            let matrix = |v: Option<&Value>| matches!(v, Some(Value::Matrix(_)));
            if a != b && !matrix(a) && !matrix(b) {
                out.push((slot, *class, index, b.cloned()));
            }
        }
    }
    out
}

/// Records `after` for the SimGroup of `object` (`before` is what it was)
/// and gives the attributes that changed to `others`, objects of the same
/// class anywhere: one undoable operation. Their places stay. With
/// `check_model` a model one of them cannot show is refused. Returns how
/// many of `others` changed.
#[allow(clippy::too_many_arguments)]
pub fn set_attrs_of_many(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    object: &ObjectAt,
    after: &SimGroup,
    others: &[ObjectAt],
    label: &str,
    check_model: bool,
) -> Result<usize> {
    check_distinct(others)?;
    let before = edit::current_group_at(game, ws, &object.0)?;
    let class = |g: &SimGroup, o: usize| {
        g.objects.get(o).map(|o| o.class).ok_or_else(|| {
            Error::InvalidArgument(format!("the SimGroup has {} object(s)", g.objects.len()))
        })
    };
    let wanted = class(&before, object.1)?;
    let changes = changed_attrs(&before, after, object.1);
    let mut groups: Vec<(&GroupAt, Vec<usize>)> = Vec::new();
    for (at, o) in others.iter().filter(|o| *o != object) {
        match groups.iter_mut().find(|(g, _)| *g == at) {
            Some((_, list)) => list.push(*o),
            None => groups.push((at, vec![*o])),
        }
    }
    let record = |ws: &mut Workspace, at: &GroupAt, was: &SimGroup, is: &SimGroup| {
        if check_model
            && let Some(problem) = compat::check_edit(game, index, Some(ws), Some(was), is)?
                .into_iter()
                .next()
        {
            return Err(Error::InvalidArgument(problem));
        }
        edit::set_group(game, ws, at, is, label)
    };
    edit::as_one(
        ws,
        |ws| {
            record(ws, &object.0, &before, after)?;
            let mut changed = 0;
            for (at, objects) in &groups {
                let was = edit::current_group_at(game, ws, at)?;
                let mut is = was.clone();
                for &o in objects {
                    if class(&is, o)? != wanted {
                        return Err(Error::InvalidArgument(format!(
                            "object {o} is of another class than object {}",
                            object.1
                        )));
                    }
                    let mut any = false;
                    for (slot, packet, attr, value) in &changes {
                        let same = is.objects[o]
                            .packets
                            .get(*slot)
                            .is_some_and(|&p| is.packets[p].class.0 == *packet);
                        if same {
                            any |= is.set_attr(o, *slot, *attr, value.clone())?;
                        }
                    }
                    changed += usize::from(any);
                }
                record(ws, at, &was, &is)?;
            }
            Ok(changed)
        },
        |_| label.to_owned(),
    )
}

/// What [`copy_to`] made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Copied {
    /// The copies in the target SimGroup with their GUIDs, in the order of
    /// the objects.
    pub objects: Vec<(usize, Guid)>,
    /// Models cloned into the target's stream: (original, clone).
    pub models: Vec<(u32, u32)>,
    /// GUID attributes and links that pointed at copied objects and now
    /// point at their copies.
    pub rewired: usize,
}

/// Copies objects of any SimGroups into the SimGroup `to`, of the same
/// level or of another, moved by `offset`: one undoable operation. A model
/// the game does not find from the stream of `to` is cloned into it, once
/// for all copies that show it; copies point at each other where the
/// originals did.
pub fn copy_to(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    objects: &[ObjectAt],
    to: &GroupAt,
    offset: [f32; 3],
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Copied> {
    check_distinct(objects)?;
    let target = edit::group_stream(game, ws, to)?;
    let parents = game.stream_parents()?;
    let reach = |stream: &str| -> HashSet<String> {
        let mut streams: HashSet<String> = ancestors(&parents, stream).into_iter().collect();
        streams.insert(stream.to_owned());
        streams
    };
    let from_target = reach(&target);
    // The originals before anything changes: `to` may be one of theirs.
    let mut sources = Vec::new();
    for (at, object) in objects {
        let g = edit::current_group_at(game, ws, at)?;
        let o = g.objects.get(*object).ok_or_else(|| {
            Error::InvalidArgument(format!(
                "the SimGroup has {} object(s), not {}",
                g.objects.len(),
                object + 1
            ))
        })?;
        let place = g
            .transform(o)
            .map(|m| std::array::from_fn(|i| m[3][i] + offset[i]));
        let stream = edit::group_stream(game, ws, at)?;
        sources.push((o.guid, g.model(o), place, stream));
    }
    edit::as_one(
        ws,
        |ws| {
            let mut done = Copied::default();
            let mut clones: HashMap<u32, u32> = HashMap::new();
            for ((at, object), (_, model, place, stream)) in objects.iter().zip(&sources) {
                let choice = match model {
                    None => ModelChoice::Template,
                    Some(id) => match clones.get(id) {
                        Some(clone) => ModelChoice::Existing(*clone),
                        None => model_from(game, index, ws, *id, &from_target, &reach(stream))?,
                    },
                };
                let cloning = matches!(choice, ModelChoice::Clone(_));
                let added = edit::add_at(
                    game,
                    index,
                    ws,
                    to,
                    (at, *object),
                    choice,
                    *place,
                    taken,
                    false,
                )?;
                if cloning && let (Some(old), Some(new)) = (*model, added.model) {
                    clones.insert(old, new);
                    done.models.push((old, new));
                }
                done.objects.push((added.object, added.guid));
            }
            let guids: HashMap<Guid, Guid> = sources
                .iter()
                .zip(&done.objects)
                .map(|((old, ..), (_, new))| (*old, *new))
                .collect();
            let copies: Vec<usize> = done.objects.iter().map(|(o, _)| *o).collect();
            let mut g = edit::current_group_at(game, ws, to)?;
            done.rewired = edit::rewire(&mut g, &copies, &guids)?;
            let doors = super::templates::rebind_entrances(&mut g, &copies, &guids)?;
            if done.rewired + doors > 0 {
                edit::set_group(game, ws, to, &g, "Join the copies")?;
            }
            Ok(done)
        },
        |_| format!("Copy {} object(s) to {target}", objects.len()),
    )
}

/// How a copy shows the model `id`: as it is when a stream of `target` has
/// it, else as a clone of the copy the original shows (one of `source`
/// first).
fn model_from(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    id: u32,
    target: &HashSet<String>,
    source: &HashSet<String>,
) -> Result<ModelChoice> {
    let mut found: Vec<(Location, String)> = index
        .entries
        .iter()
        .filter(|e| e.header.type_id == TYPE_METAMODEL && e.header.ids[3] == id)
        .map(|e| Location {
            stream: e.stream as usize,
            resource: e.resource as usize,
        })
        .filter_map(|at| Some((at, game.streams().get(at.stream)?.stream_name())))
        .collect();
    let added = ws.changes().any(|c| {
        c.is_added()
            && c.key.type_id == TYPE_METAMODEL
            && c.key.ids[3] == id
            && target.contains(&c.key.stream)
    });
    if added || found.iter().any(|(_, stream)| target.contains(stream)) {
        return Ok(ModelChoice::Existing(id));
    }
    found.sort_by_key(|(_, stream)| !source.contains(stream));
    match found.first() {
        Some((at, _)) => Ok(ModelChoice::Clone(*at)),
        None => Err(Error::InvalidArgument(format!(
            "model {id:08x} is not in the game files, and the new place does not see it"
        ))),
    }
}

/// Removes the objects: one undoable operation. The objects of a SimGroup
/// go from the last to the first, so that the numbers given stay true
/// while they go. Returns how many attributes of the objects left in these
/// SimGroups still name the GUID of a removed one
/// ([`super::refs::references_to`] finds those of the whole game).
pub fn remove_many(game: &GameInstance, ws: &mut Workspace, objects: &[ObjectAt]) -> Result<usize> {
    check_distinct(objects)?;
    let mut order: Vec<&ObjectAt> = objects.iter().collect();
    order.sort_by_key(|o| std::cmp::Reverse(o.1));
    let mut groups: Vec<&GroupAt> = Vec::new();
    let mut removed: Vec<Guid> = Vec::new();
    for (at, object) in objects {
        if !groups.contains(&at) {
            groups.push(at);
        }
        let g = edit::current_group_at(game, ws, at)?;
        removed.extend(g.objects.get(*object).map(|o| o.guid));
    }
    edit::as_one(
        ws,
        |ws| {
            for (at, object) in &order {
                edit::remove_at(game, ws, at, *object)?;
            }
            // Counted when all are gone: what named a removed object may
            // have been removed as well.
            let mut dangling = 0;
            for at in &groups {
                let g = edit::current_group_at(game, ws, at)?;
                dangling += removed
                    .iter()
                    .map(|guid| g.references_to(guid).len())
                    .sum::<usize>();
            }
            Ok(dangling)
        },
        |_| format!("Remove {} objects", objects.len()),
    )
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::testing as mini;

    #[test]
    fn an_attribute_goes_to_every_object_and_their_places_stay() {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        mini::write_town(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let (index, _) = game.build_index(|_| {});
        let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
        let yard = GroupAt::Game(Location {
            stream: game.find_stream(mini::YARD).unwrap(),
            resource: mini::YARD_SIMGROUP,
        });
        for _ in 0..2 {
            edit::duplicate_at(&game, &mut ws, &yard, 0, [1.0, 0.0, 0.0], &|_| false).unwrap();
        }
        let before = edit::current_group_at(&game, &ws, &yard).unwrap();
        let mut after = before.clone();
        after.set_model(0, None).unwrap();
        let mut moved = after.transform(&after.objects[0]).unwrap();
        moved[3][0] += 50.0;
        after.set_transform(0, moved).unwrap();
        let since = ws.head();
        let first = (yard.clone(), 0);
        let changed = set_attrs_of_many(
            &game,
            &index,
            &mut ws,
            &first,
            &after,
            &[(yard.clone(), 1)],
            "No model",
            true,
        )
        .unwrap();
        assert_eq!((changed, ws.head()), (1, since + 1));
        let now = edit::current_group_at(&game, &ws, &yard).unwrap();
        let model = |i: usize| now.model(&now.objects[i]);
        assert_eq!((model(0), model(1)), (None, None));
        assert_eq!(model(2), Some(mini::CRATE_MODEL_ID));
        let place = |g: &SimGroup, i: usize| g.transform(&g.objects[i]).unwrap();
        assert_eq!(place(&now, 0), moved);
        assert_eq!(place(&now, 1), place(&before, 1));
        ws.undo().unwrap();
        assert_eq!(edit::current_group_at(&game, &ws, &yard).unwrap(), before);
    }

    #[test]
    fn a_copied_house_opens_its_own_door() {
        use crate::level::building::Building;
        use crate::level::building_access::{Entrance, Leaf, add_objects};
        use crate::resource::simgroup::Value;
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        mini::write_town(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let (index, _) = game.build_index(|_| {});
        let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
        let yard = GroupAt::Game(Location {
            stream: game.find_stream(mini::YARD).unwrap(),
            resource: mini::YARD_SIMGROUP,
        });
        // Object 0 is the house; then its door with the trigger and the
        // relay, and those of a house that is not copied.
        let mut g = edit::current_group_at(&game, &ws, &yard).unwrap();
        let (house, other) = (g.objects[0].guid, Guid([9; 16]));
        let access = Building {
            access: Entrance {
                leaf: Leaf::Locked,
                trigger: true,
                navigation: true,
            },
            ..Default::default()
        };
        let doors = g.objects.len();
        for owner in [house, other] {
            let next = |g: &SimGroup, _: &str| {
                let mut id = [7; 16];
                id[0] = g.objects.len() as u8;
                Guid(id)
            };
            add_objects(
                &mut g,
                &access,
                &crate::level::IDENTITY,
                mini::CRATE_MODEL_ID,
                owner,
                next,
            )
            .unwrap();
        }
        let each = (g.objects.len() - doors) / 2;
        edit::set_group(&game, &mut ws, &yard, &g, "house").unwrap();
        // The messages of an object.
        let messages = |ws: &Workspace, o: usize| -> Vec<String> {
            let g = edit::current_group_at(&game, ws, &yard).unwrap();
            g.object_packets(&g.objects[o])
                .flat_map(|p| &p.attrs)
                .filter_map(|a| match &a.value {
                    Value::String(s) if s.starts_with("dt_") => Some(s.clone()),
                    _ => None,
                })
                .collect()
        };
        let of = |ws: &Workspace, o: usize, owner: Guid| {
            let found = messages(ws, o);
            let own = format!("dt_{owner}_");
            !found.is_empty() && found.iter().all(|m| m.starts_with(&own))
        };
        let all: Vec<ObjectAt> = std::iter::once(0)
            .chain(doors..doors + 2 * each)
            .map(|o| (yard.clone(), o))
            .collect();
        let since = ws.head();
        let made = duplicate_many(&game, &mut ws, &all, [1.; 3], &|_| false).unwrap();
        assert_eq!(ws.head(), since + 1, "one operation");
        for i in 0..each {
            assert!(of(&ws, made[1 + i].1, made[0].2));
            // Not of a house that was not copied, nor the originals.
            assert!(of(&ws, made[1 + each + i].1, other));
            assert!(of(&ws, doors + i, house));
        }
        let made = copy_to(&game, &index, &mut ws, &all, &yard, [2.; 3], &|_| false).unwrap();
        for i in 0..each {
            assert!(of(&ws, made.objects[1 + i].0, made.objects[0].1));
            assert!(of(&ws, made.objects[1 + each + i].0, other));
        }
    }

    #[test]
    fn objects_go_to_a_group_of_another_level_with_their_model() {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        mini::write_town(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let (index, _) = game.build_index(|_| {});
        let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
        let place = |stream, resource| {
            GroupAt::Game(Location {
                stream: game.find_stream(stream).unwrap(),
                resource,
            })
        };
        let yard = place(mini::YARD, mini::YARD_SIMGROUP);
        let level = place(mini::LEVEL, mini::SIMGROUP);
        edit::duplicate_at(&game, &mut ws, &yard, 0, [1.0, 0.0, 0.0], &|_| false).unwrap();
        let before = edit::current_group_at(&game, &ws, &level).unwrap();
        let since = ws.head();
        let both = [(yard.clone(), 0), (yard.clone(), 1)];
        let made = copy_to(
            &game,
            &index,
            &mut ws,
            &both,
            &level,
            [0.0, 5.0, 0.0],
            &|_| false,
        )
        .unwrap();
        assert_eq!(ws.head(), since + 1, "one operation");
        assert_eq!(made.objects.len(), 2);
        // The game does not find the crate from there: one clone for both.
        let [(old, clone)] = made.models[..] else {
            panic!("{:?}", made.models);
        };
        assert_eq!(old, mini::CRATE_MODEL_ID);
        assert_ne!(clone, old);
        let after = edit::current_group_at(&game, &ws, &level).unwrap();
        assert_eq!(after.objects.len(), before.objects.len() + 2);
        for (i, (o, guid)) in made.objects.iter().enumerate() {
            let object = &after.objects[*o];
            assert_eq!((object.guid, after.model(object)), (*guid, Some(clone)));
            let [x, y, z] = mini::CRATE_POSITION;
            let m = after.transform(object).unwrap();
            assert_eq!(m[3][..3], [x + i as f32, y + 5.0, z]);
        }
        // Within the stream of the model nothing is cloned.
        let same = copy_to(&game, &index, &mut ws, &both, &yard, [0.0; 3], &|_| false).unwrap();
        assert!(same.models.is_empty());
        ws.undo().unwrap();
        ws.undo().unwrap();
        assert_eq!(edit::current_group_at(&game, &ws, &level).unwrap(), before);
    }
}
