//! Models over the game's objects as an author makes them: the table of
//! materials against every material of the game, and a model with several
//! maps, a destroyed state and collision of its own over a gas pump.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;

use doctor_toolkit::game::{GameAssets, GameInstance};
use doctor_toolkit::hash::crc32;
use doctor_toolkit::import::materials::MaterialChoice;
use doctor_toolkit::import::model::{self, ImportOptions};
use doctor_toolkit::import::objects;
use doctor_toolkit::navigation::GameIndex;
use doctor_toolkit::project;
use doctor_toolkit::resource::hkx::collision::CollisionKind;
use doctor_toolkit::resource::material::{Material, ParamValue, TYPE_MATERIAL};
use doctor_toolkit::resource::material_table::{KindValue, NewMaterial, kinds};
use doctor_toolkit::resource::mesh::{self, TYPE_MESH};
use doctor_toolkit::resource::{pixels, texture};
use doctor_toolkit::scene::{self, ModelFormat, SceneImage};
use doctor_toolkit::workspace::Workspace;

/// The gas pump of a venue of Havana: an intact and a destroyed state, each
/// with a mesh and collision of its own; and another zone with it.
const NEXT: &str = "gf2/cuba/local/watson/high/terrain_001";
const PUMP: (&str, u32) = ("gf2/cuba/local/vic/high/venue_127", 0xC06E_926C);

/// The writer gives back every material of the game byte for byte, and the
/// table of kinds has the parameters of each.
#[test]
fn corpus_material_table_matches_the_game() {
    let Some(dir) = super::game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let all: Vec<Vec<u8>> = (0..game.streams().len())
        .into_par_iter()
        .flat_map_iter(|s| {
            let file = game.open_stream(s).unwrap();
            let layout = file.layout();
            (0..layout.resources.len())
                .filter(|&i| layout.resources[i].header.type_id == TYPE_MATERIAL)
                .map(|i| file.resource_data(i).unwrap())
                .collect::<Vec<_>>()
        })
        .collect();
    let unique: HashSet<&[u8]> = all.iter().map(Vec::as_slice).collect();
    let names: HashSet<&[u8]> = unique.iter().map(|d| &d[8..12]).collect();
    eprintln!("{} materials, {} different", all.len(), names.len());
    assert!(names.len() >= 9000);

    // (shader, alpha test) → parameters of the kinds by passes.
    let mut known: HashMap<[u32; 5], Vec<_>> = HashMap::new();
    for kind in kinds() {
        known.entry(kind.passes).or_default().push(kind);
    }
    let shaders: HashSet<u32> = kinds()
        .iter()
        .map(|k| crc32(k.shader.to_ascii_lowercase().as_bytes()))
        .collect();
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    for data in unique {
        let material = NewMaterial::parse(data).unwrap();
        assert_eq!(material.to_bytes().unwrap(), data, "{}", material.name);
        let passes = material.passes.map(|p| p.0);
        if passes[2] == 0 {
            continue;
        }
        assert!(
            shaders.contains(&passes[2]),
            "{} {passes:08x?}",
            material.name
        );
        let Some(kind) = known
            .get(&passes)
            .and_then(|k| k.iter().find(|k| k.flags & 1 == material.flags & 1))
        else {
            continue;
        };
        *found
            .entry(format!("{} {}", kind.shader, kind.transparency.name()))
            .or_default() += 1;
        let of_game: Vec<(&str, usize)> = material
            .params
            .iter()
            .map(|p| {
                let size = match &p.value {
                    ParamValue::Floats(v) => v.len(),
                    _ => 0,
                };
                (p.name.as_str(), size)
            })
            .collect();
        let of_table: Vec<(&str, usize)> = kind
            .params
            .iter()
            .map(|p| {
                let size = match &p.value {
                    KindValue::Numbers(v) => v.len(),
                    KindValue::Map { .. } => 0,
                };
                (p.name.as_str(), size)
            })
            .collect();
        assert_eq!(of_game, of_table, "{}", material.name);
        let made = kind.material(&material.name);
        // Where the parameters of a pass without any start says nothing: the
        // game has both 0 and the next place there.
        let ranges = |m: &NewMaterial| m.passes.map(|p| if p.2 == 0 { (p.0, 0, 0) } else { p });
        assert_eq!(ranges(&made), ranges(&material), "{}", material.name);
        assert_eq!(made.name_hash, material.name_hash, "{}", material.name);
    }
    assert_eq!(found.len(), kinds().len(), "{found:#?}");
}

/// A box with UVs around `low`..`high`.
fn block(name: &str, material: usize, low: [f32; 3], high: [f32; 3]) -> scene::ScenePart {
    let mut geometry = mesh_part(low, high);
    geometry.name = name.into();
    scene::ScenePart {
        name: name.into(),
        object: name.into(),
        material: Some(material),
        geometry,
    }
}

fn mesh_part(low: [f32; 3], high: [f32; 3]) -> doctor_toolkit::resource::mesh_build::PartGeometry {
    let mut g = doctor_toolkit::resource::mesh_build::PartGeometry::default();
    let (mut positions, mut normals, mut uv) = (Vec::new(), Vec::new(), Vec::new());
    for axis in 0..3 {
        for side in [0usize, 1] {
            let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
            let first = positions.len() as u32;
            for (u, v) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                let pick = |k: usize, s: usize| if s == 1 { high[k] } else { low[k] };
                let mut p = [0.0; 3];
                p[axis] = pick(axis, side);
                p[a] = pick(a, u);
                p[b] = pick(b, v);
                positions.push(p);
                let mut n = [0.0; 3];
                n[axis] = if side == 1 { 1.0 } else { -1.0 };
                normals.push(n);
                uv.push([u as f32, v as f32]);
            }
            let quad = if side == 1 {
                [[0, 1, 2], [0, 2, 3]]
            } else {
                [[0, 2, 1], [0, 3, 2]]
            };
            g.triangles.extend(quad.map(|t| t.map(|i| i + first)));
        }
    }
    (g.positions, g.normals, g.uv0) = (positions, Some(normals), Some(uv));
    g
}

fn picture(name: &str, pixel: impl Fn(usize, usize) -> [u8; 4]) -> SceneImage {
    let rgba: Vec<u8> = (0..64 * 64).flat_map(|i| pixel(i % 64, i / 64)).collect();
    SceneImage::png(name, pixels::encode_png(64, 64, &rgba).unwrap())
}

#[cfg(unix)]
/// One import: the intact and the destroyed pump, collision for each, a
/// material with four maps; then the exported object has it all.
#[test]
fn a_whole_object_goes_in_with_one_import_and_reads_back() {
    let Some(dir) = super::game_dir() else { return };
    // The pump also stands in a zone next door: the copy gets it all too.
    let real = GameInstance::open(&dir).unwrap();
    let mut files: Vec<String> = [PUMP.0, NEXT]
        .into_iter()
        .flat_map(|name| {
            let mut names = real.stream_ancestors(name).unwrap();
            names.push(name.to_owned());
            names
        })
        .filter_map(|name| real.find_stream(&name))
        .map(|s| real.streams()[s].rel_path.clone())
        .collect();
    files.extend(real.tocs().iter().map(|t| t.rel_path.clone()));
    files.sort();
    files.dedup();
    let refs: Vec<&str> = files.iter().map(String::as_str).collect();
    let shadow = super::shadow_game(&dir, &refs);
    let game = Arc::new(GameInstance::open(shadow.path()).unwrap());
    let stream = game.find_stream(PUMP.0).unwrap();
    let (index, _) = game.build_index(|_| {});
    let mut assets = GameAssets::new(game.clone(), &index);
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    let file = game.open_stream(stream).unwrap();
    let at = file
        .layout()
        .resources
        .iter()
        .position(|r| {
            r.header.type_id == doctor_toolkit::level::TYPE_METAMODEL && r.header.ids[3] == PUMP.1
        })
        .unwrap();
    let slots = objects::slots_of(&file.resource_data(at).unwrap()).unwrap();
    eprintln!("{slots:#?}");
    assert_eq!(slots.len(), 2);

    // The game's own object over itself: it keeps its shape, and
    // nothing is added.
    let export = |ws: &Workspace, assets: &mut GameAssets| {
        let mut assets = doctor_toolkit::workspace::EditedAssets::new(ws, assets);
        doctor_toolkit::export::metamodel::metamodel_scene(&game, Some(ws), stream, at, &mut assets)
            .unwrap()
    };
    let own = export(&ws, &mut assets);
    let own = scene::read(
        &scene::to_bytes(&own, ModelFormat::Glb).unwrap(),
        ModelFormat::Glb,
        None,
        "pump",
    )
    .unwrap();
    let plan = model::plan(
        &game,
        &ws,
        &index,
        &mut assets,
        stream,
        at,
        &own,
        &ImportOptions::default(),
    )
    .unwrap();
    assert_eq!(plan.summary.materials_new, 0, "{:#?}", plan.summary);
    assert_eq!(plan.summary.objects.len(), 2);
    // Objects with their triangles and their size to a millimetre; vertices
    // are in another order.
    let shape = |scene: &scene::Scene| -> Vec<(String, usize, [i32; 6])> {
        let part = |p: &scene::ScenePart| {
            let g = &p.geometry;
            let side = |k: usize| {
                let at = g
                    .positions
                    .iter()
                    .map(|p| (p[k % 3] * 1000.0).round() as i32);
                if k < 3 { at.min() } else { at.max() }.unwrap()
            };
            (
                p.object.clone(),
                g.triangles.len(),
                std::array::from_fn(side),
            )
        };
        scene.parts.iter().map(part).collect()
    };
    let since = ws.head();
    plan.commit(&mut ws, &game).unwrap();
    assert!(ws.changes().all(|c| !c.is_added()), "nothing new");
    assert_eq!(shape(&export(&ws, &mut assets)), shape(&own));
    ws.rollback(since).unwrap();

    let mut made = scene::Scene {
        name: "crate".into(),
        ..Default::default()
    };
    made.materials.push(scene::SceneMaterial {
        name: "doctor crate".into(),
        base_color: Some(picture("wood", |x, y| {
            [(x * 4) as u8, (y * 4) as u8, 60, 255]
        })),
        normal: Some(picture("bumps", |_, _| [128, 128, 255, 255])),
        roughness_metal: Some(picture("surface", |x, _| [0, (x * 4) as u8, 0, 255])),
        roughness: Some(1.0),
        metal: Some(0.0),
        ..Default::default()
    });
    made.parts = vec![
        block("crate", 0, [-0.5, 0.0, -0.5], [0.5, 1.5, 0.5]),
        block("crate@destroyed", 0, [-0.7, 0.0, -0.7], [0.7, 0.3, 0.7]),
        block("UCX_base", 0, [-0.5, 0.0, -0.5], [0.5, 0.7, 0.5]),
        block("UCX_top", 0, [-0.4, 0.7, -0.4], [0.4, 1.5, 0.4]),
        block(
            &format!("low@{}+collision", slots_destroyed(&slots)),
            0,
            [-0.7, 0.0, -0.7],
            [0.7, 0.3, 0.7],
        ),
    ];
    let options = ImportOptions {
        materials: vec![MaterialChoice::parse("gf_building").unwrap()],
        ..Default::default()
    };
    let plan = model::plan(&game, &ws, &index, &mut assets, stream, at, &made, &options).unwrap();
    let s = &plan.summary;
    eprintln!("{s:#?}");
    assert_eq!(
        (s.meshes.len(), s.materials_new, s.textures_imported),
        (2, 1, 3)
    );
    let collision = s.collision.as_ref().unwrap();
    assert_eq!(
        (collision.kind, collision.pieces),
        (CollisionKind::Parts, Some(2))
    );
    assert_eq!(s.more_collision.len(), 1);
    plan.commit(&mut ws, &game).unwrap();

    let back = export(&ws, &mut assets);
    assert_eq!(back.parts.len(), 2, "{:?}", back.warnings);
    for part in &back.parts {
        assert_eq!(part.geometry.triangles.len(), 12, "{}", part.object);
        assert!(objects::tag_of(&part.object).is_some());
        let material = &back.materials[part.material.unwrap()];
        assert_eq!(material.name, "doctor crate");
        assert!(material.base_color.is_some() && material.normal.is_some());
    }
    // The sources of a project build the same resources again.
    let index = GameIndex::build(&game, &|_, _| {});
    let root = temp.path().join("project");
    let new = project::NewDocument {
        name: "crate".into(),
        ..Default::default()
    };
    let mut sources = project::create_document(&game, &root, &new).unwrap();
    let report = sources.export_workspace(&game, &ws, Some(&index)).unwrap();
    assert!(report.notes.is_empty(), "{:#?}", report.notes);
    let mut built = Workspace::for_game(&game, Some(&temp.path().join("built"))).unwrap();
    let report = sources
        .build(&game, &mut built, &project::BuildOptions::default())
        .unwrap();
    assert!(report.errors.is_empty(), "{:#?}", report.errors);
    let keys =
        |ws: &Workspace| -> BTreeSet<String> { ws.changes().map(|c| c.key.to_string()).collect() };
    assert_eq!(keys(&built), keys(&ws));
    for change in ws.changes() {
        assert!(
            built.data(&change.key).unwrap() == ws.data(&change.key).unwrap(),
            "{}",
            change.key
        );
    }
    drop(sources);

    // Applied, the files hold it in both zones: the meshes name the new
    // material, which names textures that are there, and the metamodel its
    // two new collisions.
    ws.apply(&game, Default::default()).unwrap();
    let hash = crc32(b"doctor crate");
    for name in [PUMP.0, NEXT] {
        let file = game.open_stream(game.find_stream(name).unwrap()).unwrap();
        let layout = file.layout();
        let of_type = |type_id: u32| {
            (0..layout.resources.len())
                .filter(move |&i| layout.resources[i].header.type_id == type_id)
        };
        let users = of_type(TYPE_MESH)
            .filter_map(|i| mesh::load(&file, i).ok())
            .filter(|m| m.records.iter().any(|r| r.material_hash == hash))
            .count();
        assert_eq!(users, 2, "{name}");
        let material = of_type(TYPE_MATERIAL)
            .map(|i| Material::parse(&file.resource_data(i).unwrap()).unwrap())
            .find(|m| m.name_hash == hash)
            .unwrap();
        let textures: HashSet<u32> = texture::pairs(layout)
            .iter()
            .map(|p| layout.resources[p.header].header.ids[3])
            .collect();
        for (_, texture, param) in material.textures() {
            assert!(textures.contains(&texture), "{name} {}", param.name);
        }
        let pump = of_type(doctor_toolkit::level::TYPE_METAMODEL)
            .find(|&i| layout.resources[i].header.ids[3] == PUMP.1)
            .unwrap();
        let references = doctor_toolkit::import::collision::collision_references(
            &file.resource_data(pump).unwrap(),
        )
        .unwrap();
        let shapes: Vec<usize> = references
            .iter()
            .map(|ids| {
                (0..layout.resources.len())
                    .find(|&i| layout.resources[i].header.ids == *ids)
                    .unwrap()
            })
            .collect();
        assert_eq!(shapes.len(), 2);
        assert!(shapes.iter().all(|&i| i < pump), "{name}: loaded before");
        for i in shapes {
            assert!(layout.resources[i].header.data_size < 6000, "a new one");
        }
    }
    ws.unapply(&game, false).unwrap();
    for rel in &files {
        assert!(
            std::fs::read(shadow.path().join(rel)).unwrap()
                == std::fs::read(dir.join(rel)).unwrap(),
            "{rel}"
        );
    }
}

fn slots_destroyed(slots: &[objects::Slot]) -> &str {
    &slots
        .iter()
        .find(|s| s.also.iter().any(|w| w == "destroyed"))
        .unwrap()
        .tag
}
