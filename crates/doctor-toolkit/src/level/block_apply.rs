//! Record a generated block, including every shell, in a single undo step.
//! A new district has no stream index yet. Address its group by resource
//! key so the editor never needs to stage or install an intermediate mod.

use super::{
    IDENTITY, Location, RowMatrix, TYPE_SIMGROUP,
    block::{BlockPlan, BlockSpec, Lot},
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
    resource::{graph::road::ParkingPlace, simgroup::Guid},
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
    batch(
        ws,
        format!("Block {} ({} buildings)", plan.spec.id, plan.lots.len()),
        task,
    )
}

pub(super) fn batch<T>(
    ws: &mut Workspace,
    label: String,
    task: impl FnOnce(&mut Workspace) -> Result<T>,
) -> Result<T> {
    let own = !ws.batching();
    if own {
        ws.begin_batch()?;
    }
    let result = edit::as_one(ws, task, |_| label);
    if own {
        if result.is_ok() {
            // Close the cancellation window before publishing the log. A
            // cancelled wizard must never report failure after a commit.
            crate::work::no_return().inspect_err(|_| ws.cancel_batch())?;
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
        check_space(game, ws, &plan.spec)?;
        let taken = edit::game_guids(game, index);
        create_checked(
            game,
            index,
            ws,
            plan,
            &plan.district()?,
            &Surroundings::default(),
            &|g| taken.contains(g),
        )
    })
}

pub(super) fn check_space(game: &GameInstance, ws: &Workspace, spec: &BlockSpec) -> Result<()> {
    check_rect(
        game,
        ws,
        &spec.level,
        &spec.id,
        spec.min,
        std::array::from_fn(|i| spec.min[i] + spec.size[i]),
    )
}

pub(super) fn check_rect(
    game: &GameInstance,
    ws: &Workspace,
    level: &str,
    id: &str,
    min: [f32; 2],
    max: [f32; 2],
) -> Result<()> {
    let stream = format!("{}/new/{}", level, id);
    if game.find_stream(&stream).is_some() || ws.new_stream(&stream).is_some() {
        return Err(bad(format!("stream {stream} already exists")));
    }
    for grid in world_grid::level_grids(game, ws, level)? {
        for c in grid.grid.cells {
            if c.has_box()
                && [0, 1]
                    .iter()
                    .all(|&i| c.box_min[2 * i] < max[i] && c.box_max[2 * i] > min[i])
                && let Some(s) = ws.new_streams().find(|s| {
                    s.hash == c.stream_hash.0 && s.name.starts_with(&format!("{}/new/", level))
                })
            {
                return Err(bad(format!("block overlaps the new zone {}", s.name)));
            }
        }
    }

    Ok(())
}

/// Bounding box of a 3 × 6.5 m parking bay, in the same frame as the car.
pub(super) fn parking_bounds(place: &ParkingPlace) -> [[f32; 2]; 2] {
    let [x, _, z] = place.position;
    let (a, b) = place.heading.to_radians().sin_cos();
    let w = 3.25 * a.abs() + 1.5 * b.abs();
    let d = 3.25 * b.abs() + 1.5 * a.abs();
    [[x - w, z - d], [x + w, z + d]]
}

/// Other uses of this site, supplied by a multi-block project. Neighbours
/// include adjoining plots as well as bridgeheads and causeways.
#[derive(Default)]
pub(super) struct Surroundings<'a> {
    pub parking: &'a [ParkingPlace],
    pub neighbours: &'a [[[f32; 2]; 2]],
}

// Keep the triangle estimate and the built street details in sync.
pub(super) fn site(
    plan: &BlockPlan,
    district: &new_district::DistrictPlan,
    surroundings: &Surroundings,
) -> new_district::streetscape::Site {
    let mut occupied = plan.lots.iter().map(Lot::bounds).collect::<Vec<_>>();
    // Ground navigation must not take shortcuts through parked vehicles.
    occupied.extend(surroundings.parking.iter().map(parking_bounds));
    new_district::streetscape::Site::new(plan, district, surroundings, occupied)
}

// The caller has validated the plan and all plot bounds. Reuse the stock
// GUID set across blocks. edit::new_guid also checks live workspace edits.
pub(super) fn create_checked(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    plan: &BlockPlan,
    district: &new_district::DistrictPlan,
    surroundings: &Surroundings,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<CreatedDistrict> {
    let game = Arc::new(game.clone());
    let site = site(plan, district, surroundings);
    let mut made = new_district::create_around(&game, index, ws, district, taken, &site)?;
    let key = ws
        .new_stream_resources(&made.stream)
        .into_iter()
        .find(|c| c.key.type_id == TYPE_SIMGROUP)
        .ok_or_else(|| bad("missing block SimGroup"))?
        .key
        .clone();
    let target = GroupAt::Added(key);
    buildings(&game, index, ws, plan, target.clone(), taken)?;
    if let Some(profile) = plan.spec.population {
        profile.install(&game, ws, &plan.spec, &target, taken)?;
        made.notes
            .push("Local population limits set. Verify effective counts in game.".into());
    }
    let check = new_district::check(&game, index, ws, &made.stream, true)?;
    for item in check.items {
        if item.status == crate::npc::Status::Problem {
            return Err(bad(item.text));
        }
        if item.what == "place" {
            made.notes.push(item.text);
        }
    }
    made.notes.push(
        "Land overlap is sampled. Check the full coastline and all approaches in the editor."
            .into(),
    );
    Ok(made)
}

// A newly added building can overlap the proposed site even if its centre
// is outside. Use its actual mesh bounds (including stairs) in world space.
// Original city meshes often contain an entire street or the ground. Their
// AABBs would block every placement, so only check original object origins.
pub(crate) fn added_bounds(
    ws: &Workspace,
    stream: &str,
    model: u32,
    matrix: &RowMatrix,
) -> Result<[[f32; 3]; 2]> {
    let mut min = [matrix[3][0], matrix[3][1], matrix[3][2]];
    let mut max = min;
    visit_added_meshes(ws, stream, model, |mesh| {
        for x in [mesh.aabb_min[0], mesh.aabb_max[0]] {
            for y in [mesh.aabb_min[1], mesh.aabb_max[1]] {
                for z in [mesh.aabb_min[2], mesh.aabb_max[2]] {
                    let p = super::building::world(matrix, [x, y, z]);
                    for i in 0..3 {
                        min[i] = min[i].min(p[i]);
                        max[i] = max[i].max(p[i]);
                    }
                }
            }
        }
        Ok(())
    })?;
    Ok([min, max])
}

/// Match the eight local corners of a single structural ground slab.
/// A whole-model box includes stairs, overhanging trim and projecting signs.
/// Those extras must neither exclude a match nor hide a smaller footprint.
pub(crate) fn matches_floor(
    ws: &Workspace,
    stream: &str,
    model: u32,
    width: f32,
    depth: f32,
) -> Result<bool> {
    let mut found = false;
    visit_added_meshes(ws, stream, model, |mesh| {
        for record in &mesh.records {
            if floor_corners(&mesh.vertices(record)?.positions, width, depth) {
                found = true;
                break;
            }
        }
        Ok(())
    })?;
    Ok(found)
}

fn floor_corners(points: &[[f32; 3]], width: f32, depth: f32) -> bool {
    // Building::scene places the floor at +4 cm, with a 22 cm slab.
    // 2 cm per side allows half-float vertices while remaining stricter
    // than the old 10 cm whole-width tolerance.
    let mut mask = 0u8;
    for &[x, y, z] in points {
        if (x.abs() - width * 0.5).abs() < 0.02
            && (z.abs() - depth * 0.5).abs() < 0.02
            && ((y + 0.18).abs() < 0.02 || (y - 0.04).abs() < 0.02)
        {
            let corner = u8::from(x > 0.) | (u8::from(y > 0.) << 1) | (u8::from(z > 0.) << 2);
            mask |= 1 << corner;
        }
    }
    mask == u8::MAX
}

fn visit_added_meshes(
    ws: &Workspace,
    stream: &str,
    model: u32,
    mut visit: impl FnMut(&crate::resource::mesh::Model) -> Result<()>,
) -> Result<()> {
    let data = |kind, id| {
        let c = ws.changes().find(|c| {
            c.is_added() && c.key.stream == stream && c.key.type_id == kind && c.key.ids[3] == id
        });
        match c {
            Some(c) => ws.data(&c.key),
            None => Ok(None),
        }
    };
    if let Some(mm) = data(super::TYPE_METAMODEL, model)? {
        for r in crate::resource::metamodel::resource_refs(&mm)? {
            if r.type_id.0 == super::TYPE_MESH
                && let Some(bytes) = data(super::TYPE_MESH, r.target_id())?
            {
                let v = data(super::TYPE_MESH_VOLATILE, !r.target_id())?.unwrap_or_default();
                let mesh = crate::resource::mesh::Model::parse(&bytes, &v)?;
                visit(&mesh)?;
            }
        }
    }
    Ok(())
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
        if plan.spec.population.is_some() {
            return Err(bad("local population profiles require new land"));
        }
        if !plan.spec.connect.is_empty() {
            return Err(bad("city connections require the new land mode"));
        }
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
                if let Some(model) = group.model(o)
                    && let Some(matrix) = group.transform(o)
                {
                    let [min, max] = added_bounds(ws, &stream, model, &matrix)?;
                    if let Some(lot) = plan.lots.iter().find(|l| {
                        let [lo, hi] = l.bounds();
                        max[0] >= lo[0]
                            && max[2] >= lo[1]
                            && min[0] <= hi[0]
                            && min[2] <= hi[1]
                            && max[1] >= l.position[1] - 1.
                            && min[1]
                                <= l.position[1] + l.building.height * f32::from(l.building.storeys)
                    }) {
                        return Err(bad(format!(
                            "building {} overlaps object {i} in {stream}#{resource}",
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

// General model import can fall back to a sample material. A portable
// house names the exact materials to reproduce, so fail explicitly on
// missing name or texture pair before committing an unintended façade.
#[derive(Default)]
struct CheckedMaterials {
    names: std::collections::HashSet<String>,
    textures: std::collections::HashSet<u32>,
}
impl CheckedMaterials {
    fn require(
        &mut self,
        assets: &mut crate::game::GameAssets,
        lot: &Lot,
        scene: &crate::scene::Scene,
    ) -> Result<()> {
        use crate::{export::gltf::AssetSource, hash::crc32};
        for desc in &scene.materials {
            let name = desc.name.trim();
            let lower = name.to_ascii_lowercase();
            if !self.names.insert(lower.clone()) {
                continue;
            }
            crate::work::check()?;
            let material = assets
                .material(crc32(lower.as_bytes()))
                .filter(|m| m.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| bad(format!("lot {} needs game material `{name}`", lot.id)))?;
            for (_, hash, _) in material.textures() {
                if hash != 0 && self.textures.insert(hash) && assets.texture(hash).is_none() {
                    return Err(bad(format!(
                        "lot {}: material `{name}` needs a complete texture pair {hash:08x}",
                        lot.id
                    )));
                }
            }
        }
        Ok(())
    }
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
    // Reuse material and texture lookups across every shell in this block.
    let mut assets = crate::game::GameAssets::new(game.clone(), index);
    let mut checker = crate::create::ReferenceChecker::new(game)?;
    let mut materials = CheckedMaterials::default();
    for lot in &plan.lots {
        crate::work::check()?;
        let name = format!("{}_lot_{}", plan.spec.id, lot.id);
        let scene = lot.building.scene()?;
        materials.require(&mut assets, lot, &scene)?;
        let mut import = new_district::plan_model(
            &mut checker,
            index,
            ws,
            &mut assets,
            (template.stream, template.resource),
            &scene,
            name.clone(),
            true,
        )?;
        import.put_into_checked(&mut checker, ws, &stream, Some(&mut assets))?;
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

#[cfg(test)]
mod tests {
    use crate::level::block::{BlockSpec, generate};

    #[test]
    fn storefront_trim_and_bank_signs_do_not_change_the_installed_floor() {
        let project = crate::level::city::Project::brooklyn().unwrap();
        let mut oversized = false;
        for lot in project.blocks.iter().flat_map(|b| &b.pins) {
            let b = &lot.building;
            let scene = b.scene().unwrap();
            let (lo, hi) = crate::import::placement::bounds(&scene.parts, |_| true).unwrap();
            oversized |= hi[0] - lo[0] > b.width + 0.1;
            let has = |w, d| {
                scene
                    .parts
                    .iter()
                    .any(|p| super::floor_corners(&p.geometry.positions, w, d))
            };
            assert!(has(b.width, b.depth));
            assert!(!has(b.width + 0.1, b.depth));
            assert!(!has(b.width, b.depth - 0.1));
        }
        assert!(oversized, "exercise a model wider than its structural slab");
    }

    #[test]
    fn large_block_preview_warns_about_the_corners() {
        for (size, expected) in [
            ([120., 160.], false),
            ([300., 64.], false),
            ([300., 300.], true),
        ] {
            let plan = generate(&BlockSpec {
                size,
                ..Default::default()
            })
            .unwrap();
            assert_eq!(
                plan.warnings.iter().any(|w| w.contains("loading radius")),
                expected
            );
        }
    }
}
