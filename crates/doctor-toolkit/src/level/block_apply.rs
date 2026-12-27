//! Record a generated block, including every shell, in a single undo step.
//! A new district has no stream index yet. Address its group by resource
//! key so the editor never needs to stage or install an intermediate mod.

use super::{
    IDENTITY, Location, RowMatrix, TYPE_SIMGROUP,
    block::{BlockPlan, Lot},
    building::Placement,
    building_access, building_library,
    edit::{self, GroupAt},
    new_district::{self, CreatedDistrict},
    place::Placed,
    world_grid,
};
use crate::{
    Error, Result,
    game::{GameInstance, ResourceIndex},
    resource::simgroup::Guid,
    workspace::{Workspace, key::normalize_stream},
};
use std::sync::Arc;

fn bad(what: impl Into<String>) -> Error {
    Error::InvalidArgument(what.into())
}

fn frame(lot: &Lot) -> RowMatrix {
    let [x, z] = lot.facing.direction();
    let mut m = IDENTITY;
    m[0] = [-z, 0., x, 0.];
    m[2] = [-x, 0., -z, 0.];
    m[3][..3].copy_from_slice(&lot.position);
    m
}

// Join an editor batch when there is one. Otherwise, write the workspace
// log only after the last building has succeeded and the edits are joined.
fn record<T>(
    ws: &mut Workspace,
    plan: &BlockPlan,
    task: impl FnOnce(&mut Workspace) -> Result<T>,
) -> Result<T> {
    plan.validate()?;
    let own = !ws.batching();
    if own {
        ws.begin_batch()?;
    }
    let result = edit::as_one(ws, task, |_| {
        format!("Block {} ({} buildings)", plan.spec.id, plan.lots.len())
    });
    if own {
        if result.is_ok() {
            ws.end_batch()?;
        } else {
            ws.cancel_batch();
        }
    }
    result
}

/// Make a new district with its own land, roads and buildings. Occupied
/// land detected by the district check is an error, not a partial edit.
pub fn create(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    plan: &BlockPlan,
) -> Result<CreatedDistrict> {
    record(ws, plan, |ws| {
        let game = Arc::new(game.clone());
        let district = plan.spec.district()?;
        let spec = &plan.spec;
        for grid in world_grid::level_grids(&game, ws, &spec.level)? {
            for c in grid.grid.cells {
                if c.has_box()
                    && [0, 1].iter().all(|&i| {
                        c.box_min[2 * i] < spec.min[i] + spec.size[i]
                            && c.box_max[2 * i] > spec.min[i]
                    })
                    && let Some(s) = ws.new_streams().find(|s| {
                        s.hash == c.stream_hash.0
                            && s.name.starts_with(&format!("{}/new/", spec.level))
                    })
                {
                    return Err(bad(format!("block overlaps the new zone {}", s.name)));
                }
            }
        }
        let taken = edit::game_guids(&game, index);
        let made = new_district::create(&game, index, ws, &district, &|g| taken.contains(g))?;
        let check = new_district::check(&game, index, ws, &made.stream, true)?;
        if let Some(problem) = check
            .items
            .into_iter()
            .find(|i| i.status == crate::npc::Status::Problem)
        {
            return Err(bad(problem.text));
        }
        let key = ws
            .new_stream_resources(&made.stream)
            .into_iter()
            .find(|c| c.key.type_id == TYPE_SIMGROUP)
            .ok_or_else(|| bad("missing block SimGroup"))?
            .key
            .clone();
        buildings(&game, index, ws, plan, GroupAt::Added(key), &|g| {
            taken.contains(g)
        })?;
        Ok(made)
    })
}

/// Place only the shells on an existing, flat and empty plot. The
/// destination stream supplies a SimGroup, never mission or prop logic.
pub fn apply(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    plan: &BlockPlan,
    stream: &str,
) -> Result<Vec<Placed>> {
    record(ws, plan, |ws| {
        if plan.lots.is_empty() {
            return Err(bad("the plan has no buildings to place"));
        }
        let stream = normalize_stream(stream.trim());
        if !stream.starts_with(&format!("{}/", plan.spec.level)) || ws.new_stream(&stream).is_some()
        {
            return Err(bad("choose an existing game stream in the same city"));
        }
        let s = game
            .find_stream(&stream)
            .ok_or_else(|| bad(format!("no stream {stream}")))?;
        let file = game.open_stream(s)?;
        let mut dest = None;
        for (resource, r) in file.layout().resources.iter().enumerate() {
            if r.header.type_id != TYPE_SIMGROUP {
                continue;
            }
            let location = Location {
                stream: s,
                resource,
            };
            let group = edit::current_group(game, ws, location)?;
            for (i, o) in group.objects.iter().enumerate() {
                if group.model(o).is_some()
                    && let Some(matrix) = group.transform(o)
                {
                    let [x, y, z, _] = matrix[3];
                    if let Some(lot) = plan.lots.iter().find(|l| {
                        let [lo, hi] = l.bounds();
                        x >= lo[0]
                            && z >= lo[1]
                            && x <= hi[0]
                            && z <= hi[1]
                            && y >= l.position[1] - 1.
                            && y <= l.position[1]
                                + l.building.height * f32::from(l.building.storeys)
                    }) {
                        return Err(bad(format!(
                            "building {} covers the origin of object {i} in {stream}#{resource}",
                            lot.id
                        )));
                    }
                }
            }
            dest.get_or_insert(location);
        }
        let at = dest.ok_or_else(|| bad(format!("no SimGroup in {stream}")))?;
        let taken = edit::game_guids(game, index);
        let installed = buildings(&Arc::new(game.clone()), index, ws, plan, at.into(), &|g| {
            taken.contains(g)
        })?;
        Ok(installed
            .into_iter()
            .map(|(p, object)| Placed {
                group: at,
                object,
                guid: p.guid,
                model: p.model,
                label: format!("Block {}", plan.spec.id),
            })
            .collect())
    })
}

fn buildings(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &mut Workspace,
    plan: &BlockPlan,
    group: GroupAt,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Vec<(Placement, usize)>> {
    let (template, source, example) = new_district::shell_template(game, &plan.spec.level)?;
    let stream = edit::group_stream(game, ws, &group)?;
    let mut objects = edit::current_group_at(game, ws, &group)?;
    let mut added = Vec::new();
    for lot in &plan.lots {
        crate::work::check()?;
        let name = format!("{}_lot_{}", plan.spec.id, lot.id);
        let mut import = new_district::plan_model(
            game,
            index,
            ws,
            (template.stream, template.resource),
            &lot.building.scene()?,
            name.clone(),
            true,
        )?;
        import.put_into(game, ws, &stream)?;
        let model = import
            .new_metamodel()
            .filter(|_| import.summary.collision.is_some())
            .ok_or_else(|| bad(format!("building {} needs collision and a model", lot.id)))?;
        import.commit(ws, game)?;
        let guid = edit::new_guid(ws, &objects, &format!("{stream}/{name}"), taken);
        let object = objects.copy_object_from(&source, example, guid)?;
        let matrix = frame(lot);
        objects.set_transform(object, matrix)?;
        objects.set_model(object, Some(model))?;
        added.push((
            Placement {
                group: group.clone(),
                guid,
                model,
                matrix,
            },
            object,
        ));
    }
    if !added.is_empty() {
        edit::set_group(game, ws, &group, &objects, "Block buildings")?;
    }
    for (lot, (placed, _)) in plan.lots.iter().zip(&added) {
        crate::work::check()?;
        building_access::install_at(game, index, ws, &lot.building, placed, template, taken)?;
        building_library::install_at(game, index, ws, &lot.building, placed)?;
    }
    Ok(added)
}
