//! Inspect an exact stream copy and its workspace overrides. The bounds
//! enclose all LODs. A nearby door in the same SimGroup stream is a clue,
//! not proof of an entrance or its accessibility.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use doctor_toolkit::level::{
    Found, LevelSource, Location, RowMatrix, TYPE_MESH, TYPE_METAMODEL, TYPE_SIMGROUP, TYPE_TREE,
    model::{self, MetaModels},
};
use doctor_toolkit::resource::{
    hkx::TYPE_HKX, metamodel::MetaModel, simgroup::SimGroup, texture::TYPE_TG4H,
};

type Point = [f32; 3];

#[derive(Default, Debug)]
pub(super) struct Report {
    pub size: Option<Point>,
    pub materials: BTreeSet<String>,
    pub lod: Vec<[f32; 2]>,
    pub collisions: usize,
    pub triangles: usize,
    pub meshes: usize,
    pub copies: usize,
    pub doors: Vec<Point>,
    pub dependencies: BTreeSet<(String, bool)>,
    pub missing: BTreeSet<String>,
}

struct Reading<'a>(&'a LevelSource, BTreeSet<u32>);

impl MetaModels for Reading<'_> {
    fn metamodel(&mut self, id: u32) -> Option<Arc<MetaModel>> {
        self.1.insert(id);
        self.0.metamodel(id)
    }
}

#[derive(Clone, Copy)]
struct Bounds(Point, Point);

impl Bounds {
    fn include(&mut self, p: Point) {
        for (i, v) in p.into_iter().enumerate() {
            self.0[i] = self.0[i].min(v);
            self.1[i] = self.1[i].max(v);
        }
    }

    fn transformed(&self, m: &RowMatrix) -> Self {
        let mut out = Self([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for mask in 0..8 {
            let [x, y, z] = [0, 1, 2].map(|i| {
                if mask & (1 << i) == 0 {
                    self.0[i]
                } else {
                    self.1[i]
                }
            });
            out.include([0, 1, 2].map(|i| m[3][i] + x * m[0][i] + y * m[1][i] + z * m[2][i]));
        }
        out
    }

    fn near(&self, p: Point) -> bool {
        (0..3).all(|i| p[i] >= self.0[i] - 1. && p[i] <= self.1[i] + 1.)
    }
}

impl Report {
    fn add(&mut self, source: &LevelSource, found: Option<Found>, kind: &str, id: u32) {
        if let Some(at) = found {
            self.dependencies.insert((
                source.game.streams()[at.stream()].stream_name(),
                at.in_scope(),
            ));
        } else {
            self.missing.insert(format!("{kind} {id:08x}"));
        }
    }

    pub fn read(context: &super::super::preview::LevelContext, stream: usize, id: u32) -> Self {
        let source = &context.source;
        let mut report = Self::default();
        let mut read = Reading(source, BTreeSet::new());
        let desc = model::expand(id, &mut read);
        for id in read.1 {
            report.add(source, source.find(TYPE_METAMODEL, id), "metamodel", id);
        }
        for id in desc.missing {
            report.missing.insert(format!("metamodel {id:08x}"));
        }
        let mut collisions = BTreeMap::new();
        for marker in desc.collisions {
            let id = marker.resource;
            let count = collisions.entry(id).or_insert_with(|| {
                report.add(source, source.find(TYPE_HKX, id), "hkx", id);
                source.collision(id).ok().map(|shape| shape.triangles.len())
            });
            if let Some(triangles) = *count {
                report.collisions += 1;
                report.triangles += triangles;
            } else {
                report.missing.insert(format!("hkx {id:08x}"));
            }
        }
        for marker in desc.trees {
            report.add(
                source,
                source.find(TYPE_TREE, marker.resource),
                "treemodel",
                marker.resource,
            );
        }
        let mut meshes = BTreeMap::new();
        let mut materials = BTreeSet::new();
        let mut bounds = Bounds([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for piece in desc.pieces {
            if let Some(lod) = piece.lod
                && !report.lod.contains(&lod)
            {
                report.lod.push(lod);
            }
            let mesh = piece.mesh;
            let local = meshes.entry(mesh).or_insert_with(|| {
                report.add(source, source.find(TYPE_MESH, mesh), "mesh", mesh);
                let Ok(model) = source.mesh(mesh) else {
                    report.missing.insert(format!("mesh {mesh:08x}"));
                    return None;
                };
                report.meshes += 1;
                materials.extend(model.records.iter().map(|r| r.material_hash));
                Some(Bounds(model.aabb_min, model.aabb_max))
            });
            if let Some(local) = local {
                let b = local.transformed(&piece.matrix);
                bounds.include(b.0);
                bounds.include(b.1);
            }
        }
        if report.meshes > 0 {
            report.size = Some([0, 1, 2].map(|i| bounds.1[i] - bounds.0[i]));
        }
        report
            .lod
            .sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        if !materials.is_empty() {
            let assets = context.materials();
            for hash in materials {
                report.add(source, assets.find(source, hash), "material", hash);
                if let Some(material) = assets.material(source, hash) {
                    for (_, texture, _) in material.textures() {
                        if texture != 0 {
                            report.add(source, source.find(TYPE_TG4H, texture), "tg4h", texture);
                        }
                    }
                    report.materials.insert(material.name);
                } else {
                    report.missing.insert(format!("material {hash:08x}"));
                }
            }
        }
        let mut placed = Vec::new();
        let mut doors = Vec::new();
        for resource in source.lookup.in_stream(stream, TYPE_SIMGROUP) {
            let Ok(group) = source
                .resource_data(Location { stream, resource })
                .and_then(|bytes| SimGroup::parse(&bytes))
            else {
                report.missing.insert(format!("simgroup #{resource}"));
                continue;
            };
            for object in &group.objects {
                let Some(matrix) = group.transform(object) else {
                    continue;
                };
                if group.model(object) == Some(id) {
                    placed.push(bounds.transformed(&matrix));
                } else if matches!(object.class_name(), Some("Door" | "CSADoor")) {
                    let [x, y, z, _] = matrix[3];
                    doors.push([x, y, z]);
                }
            }
        }
        report.copies = placed.len();
        if report.size.is_some() {
            doors.retain(|p| placed.iter().any(|b| b.near(*p)));
            report.doors = doors;
        }
        report
    }
}

#[test]
fn architecture_bounds_apply_rotation_before_door_proximity() {
    let source = Bounds([-3., 0., -5.], [3., 3., 5.]);
    let matrix = [
        [0., 0., 1., 0.],
        [0., 1., 0., 0.],
        [-1., 0., 0., 0.],
        [40., 3., 60., 1.],
    ];
    let world = source.transformed(&matrix);
    assert_eq!(world.0, [35., 3., 57.]);
    assert_eq!(world.1, [45., 6., 63.]);
    assert!(world.near([45.5, 4., 60.]));
    assert!(!world.near([45.5, 4., 64.1]));
    assert!(!world.near([40., 9., 60.]));
}
