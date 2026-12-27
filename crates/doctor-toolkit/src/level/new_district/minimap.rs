//! The HUD map is the static mesh referenced directly by Map3dEntity.0
//! in <level>/local. It is independent of the Don's View metamodel.
use super::{DistrictPlan, Land, Surface, bad};
use crate::Result;
use crate::game::GameInstance;
use crate::level::{TYPE_MESH, TYPE_MESH_VOLATILE, TYPE_SIMGROUP};
use crate::resource::mesh_build::{self, BuildOptions, PartGeometry};
use crate::resource::mesh_image::{DataRef, MeshImage};
use crate::resource::simgroup::{SimGroup, Value};
use crate::workspace::{ResourceEdit, StorageChoice, Workspace};

const MAP_ENTITY: u32 = 0x99d0_0d70;

// Samples in each game's map colour table, measured in native mesh UVs
// under street and pedestrian graph nodes. No texture data is copied.
fn palette(level: &str, surface: Surface) -> [f32; 2] {
    match (level, surface) {
        ("gf2/miami", Surface::Road) => [0.067, 0.416],
        ("gf2/miami", _) => [0.307, 0.450],
        ("gf2/cuba", Surface::Road) => [0.120, 0.379],
        ("gf2/cuba", _) => [0.373, 0.379],
        (_, Surface::Road) => [0.115, 0.370],
        _ => [0.336, 0.379],
    }
}

fn geometry(land: &Land, plan: &DistrictPlan, material: u32) -> Vec<PartGeometry> {
    let mut parts = Vec::new();
    for (i, (surface, sheet)) in land.sheets.iter().enumerate() {
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        let mut used = vec![None; sheet.positions.len()];
        for &face in &sheet.triangles {
            let [a, b, c] = face.map(|k| sheet.positions[k as usize]);
            let up = (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]);
            if up <= 0.00001 {
                continue;
            }
            triangles.push(face.map(|k| {
                let k = k as usize;
                *used[k].get_or_insert_with(|| {
                    let [x, y, z] = sheet.positions[k];
                    positions.push([x, y + 0.05, z]);
                    positions.len() as u32 - 1
                })
            }));
        }
        if !triangles.is_empty() {
            parts.push(PartGeometry {
                name: format!("district_{}_{}", plan.id, i),
                material_hash: material,
                normals: Some(vec![[0., 1., 0.]; positions.len()]),
                uv0: Some(vec![palette(&plan.level, *surface); positions.len()]),
                positions,
                triangles,
                ..Default::default()
            });
        }
    }
    parts
}

/// Preserve all existing vertex and index bytes, grid data and records,
/// even on repeated edits. The writer relocates pointers, while the
/// non-pointer D3D buffer ordinals must be offset explicitly.
fn append(base: &mut MeshImage, mut addition: MeshImage) -> Result<()> {
    let vb = base.vertex_buffers.len();
    let ib = base.index_buffers.len();
    if base
        .vertex_buffers
        .iter()
        .chain(&base.index_buffers)
        .any(|b| b.is_cpu())
        || !base.bones.is_empty()
    {
        return Err(bad("expected a static HUD map mesh"));
    }
    for rec in &mut addition.records {
        let (DataRef::Buffer { buffer: v, .. }, DataRef::Buffer { buffer: i, .. }) =
            (&mut rec.vertices, &mut rec.indices)
        else {
            return Err(bad("expected a static map record"));
        };
        *v += vb;
        *i += ib;
        for (at, by) in [(0x60, ib), (0x64, vb), (0x6c, vb)] {
            let n = rec.u32_at(at);
            if n != u32::MAX {
                rec.set_u32(at, n + by as u32);
            }
        }
    }
    let mut distance2 = 0.;
    for k in 0..3 {
        base.aabb_min[k] = base.aabb_min[k].min(addition.aabb_min[k]);
        base.aabb_max[k] = base.aabb_max[k].max(addition.aabb_max[k]);
        distance2 += (base.bounding_sphere[k] - addition.bounding_sphere[k]).powi(2);
    }
    base.bounding_sphere[3] =
        base.bounding_sphere[3].max(distance2.sqrt() + addition.bounding_sphere[3]);
    base.has_volatile |= addition.has_volatile;
    base.records.extend(addition.records);
    base.vertex_buffers.extend(addition.vertex_buffers);
    base.index_buffers.extend(addition.index_buffers);
    Ok(())
}

pub(super) fn add(
    game: &GameInstance,
    ws: &mut Workspace,
    plan: &DistrictPlan,
    land: &Land,
    buildings: &super::map::Buildings,
) -> Result<String> {
    let name = format!("{}/local", plan.level);
    let s = game
        .find_stream(&name)
        .ok_or_else(|| bad(format!("no {name}")))?;
    let file = game.open_stream(s)?;
    let resources = &file.layout().resources;
    let mut maps = Vec::new();
    for (r, header) in resources.iter().enumerate() {
        if header.header.type_id != TYPE_SIMGROUP {
            continue;
        }
        let group = SimGroup::parse(&ws.current_data(game, s, r)?)?;
        for object in &group.objects {
            if object.class == MAP_ENTITY
                && let Some(Value::Guid(g)) = group.attr(object, MAP_ENTITY, 0)
                && let Some(id) = g.resource_id()
            {
                maps.push(id);
            }
        }
    }
    let [id] = maps[..] else {
        return Ok(format!(
            "HUD map unchanged: expected one Map3dEntity in {name}"
        ));
    };
    let find = |ty, id| {
        let mut hits = resources
            .iter()
            .enumerate()
            .filter(|(_, r)| r.header.type_id == ty && r.header.ids[3] == id);
        let (index, _) = hits.next()?;
        hits.next().is_none().then_some(index)
    };
    let (Some(m), Some(v)) = (find(TYPE_MESH, id), find(TYPE_MESH_VOLATILE, !id)) else {
        return Ok(format!(
            "HUD map unchanged: missing or ambiguous mesh pair in {name}"
        ));
    };
    let mut base = MeshImage::parse(&ws.current_data(game, s, m)?, &ws.current_data(game, s, v)?)?;
    let material = if plan.level == "gf2/cuba" {
        0xd4ad_919e
    } else {
        0xe859_7366
    };
    if !base
        .records
        .iter()
        .any(|r| r.u32_at(0x0c) == material && r.u8_at(7) == 5)
    {
        return Ok(format!("HUD map unchanged: unknown colour table in {name}"));
    }
    let mut parts = geometry(land, plan, material);
    parts.extend(buildings.hud(material));
    if parts.is_empty() {
        return Ok("HUD map unchanged: no upward-facing land triangles".into());
    }
    let (addition, _) = mesh_build::build(
        &parts,
        &BuildOptions {
            name: base.name.clone(),
            format: Some(5),
            template: Some(&base),
            ..Default::default()
        },
    )?;
    append(&mut base, addition)?;
    let (mesh, volatile) = base.encode()?;
    let edit = |index, data| ResourceEdit {
        index,
        data,
        storage: StorageChoice::Keep,
    };
    ws.change_resources(
        game,
        "District on HUD map",
        &[(s, vec![edit(m, mesh), edit(v, volatile)])],
        &[],
    )?;
    Ok(format!(
        "HUD map: {} surface(s) added in {name}",
        parts.len()
    ))
}
