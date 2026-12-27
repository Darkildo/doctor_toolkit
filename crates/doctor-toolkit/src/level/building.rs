//! A compact building recipe. All surfaces and openings belong to one
//! mesh, so triangle collision and the visible shell agree. Local Y is up,
//! the front entrance faces −Z and the external flights are on +Z.
use crate::resource::mesh_build::PartGeometry;
use crate::scene::{Scene, SceneMaterial, ScenePart, math::normalize3};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

type V = [f32; 3];

/// A shell and the frame its door, graph and furniture share. The group may
/// be in a new district whose stream has no GameInstance index yet.
pub(super) struct Placement {
    pub group: super::edit::GroupAt,
    pub guid: crate::resource::simgroup::Guid,
    pub model: u32,
    pub matrix: super::RowMatrix,
}

impl Placement {
    pub fn unturned(placed: &super::place::Placed, position: V) -> Self {
        let mut matrix = super::IDENTITY;
        matrix[3][..3].copy_from_slice(&position);
        Self {
            group: placed.group.into(),
            guid: placed.guid,
            model: placed.model,
            matrix,
        }
    }
}

pub(super) fn world(matrix: &super::RowMatrix, [x, y, z]: V) -> V {
    [0, 1, 2].map(|i| matrix[3][i] + x * matrix[0][i] + y * matrix[1][i] + z * matrix[2][i])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Flight {
    Stairs,
    Ramp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Building {
    pub width: f32,
    pub depth: f32,
    pub storeys: u8,
    pub height: f32,
    pub door: f32,
    pub windows: bool,
    pub roof_access: bool,
    pub flight: Flight,
    pub wall_material: String,
    pub slab_material: String,
    #[serde(default)]
    pub furnishing: super::building_library::Furnishing,
    #[serde(default)]
    pub access: super::building_access::Entrance,
}
impl Default for Building {
    fn default() -> Self {
        Self {
            width: 14.,
            depth: 8.,
            storeys: 1,
            height: 3.4,
            door: 2.4,
            windows: true,
            roof_access: true,
            flight: Flight::Ramp,
            wall_material: "filler_117_v1_brick_01".into(),
            slab_material: "Concrete_003_dirty_grey_006".into(),
            furnishing: Default::default(),
            access: Default::default(),
        }
    }
}

/// A parallelepiped, possibly sloping along X. Each face has its own UVs
/// and outward normals. Adjacent steps have a flat tread and a true riser.
pub(super) fn solid(mesh: &mut PartGeometry, lo: V, hi: V, rise: f32) {
    let point = |i: u8| {
        [
            if i & 1 != 0 { hi[0] } else { lo[0] },
            (if i & 2 != 0 { hi[1] } else { lo[1] }) + if i & 1 != 0 { rise } else { 0. },
            if i & 4 != 0 { hi[2] } else { lo[2] },
        ]
    };
    let sub = |a: V, b: V| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let len = |a: V| a[0].hypot(a[1]).hypot(a[2]);
    for face in [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ] {
        let q = face.map(point);
        let [a, b, c] = sub(q[1], q[0]);
        let [d, e, f] = sub(q[3], q[0]);
        let normal = normalize3([b * f - c * e, c * d - a * f, a * e - b * d]);
        let (u, v) = (len([a, b, c]) * 0.5, len([d, e, f]) * 0.5);
        let n = mesh.positions.len() as u32;
        mesh.positions.extend(q);
        mesh.normals.get_or_insert_default().extend([normal; 4]);
        // Winding alternates between vertical and horizontal first edges.
        // Project all four walls onto a shared elevation so courses also
        // line up across lintels, sills and individual pieces of a wall.
        let uv = if normal[1].abs() < 1e-5 {
            q.map(|[x, y, z]| [(normal[2] * x - normal[0] * z) * 0.5, -y * 0.5])
        } else {
            [[0., v], [u, v], [u, 0.], [0., 0.]]
        };
        mesh.uv0.get_or_insert_default().extend(uv);
        mesh.triangles
            .extend([[n, n + 1, n + 2], [n, n + 2, n + 3]]);
    }
}

impl Building {
    pub fn warehouse() -> Self {
        Self {
            width: 24.,
            depth: 18.,
            door: 5.,
            height: 4.,
            windows: false,
            roof_access: false,
            ..Self::default()
        }
    }

    pub fn lookout() -> Self {
        Self {
            width: 12.,
            depth: 6.,
            storeys: 3,
            flight: Flight::Stairs,
            ..Self::default()
        }
    }

    pub fn valid(&self) -> bool {
        (12.0..=36.0).contains(&self.width)
            && (6.0..=28.0).contains(&self.depth)
            && (1..=4).contains(&self.storeys)
            && (3.0..=4.0).contains(&self.height)
            && (1.2..=5.).contains(&self.door)
            && self.furnishing.fits(self)
            && [&self.wall_material, &self.slab_material]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
    }

    /// Build in memory, without adding files to a project.
    pub fn scene(&self) -> Result<Scene> {
        if !self.valid() {
            return Err(Error::InvalidArgument(
                "Invalid building dimensions or materials".into(),
            ));
        }
        let mut walls = PartGeometry {
            name: "walls".into(),
            ..Default::default()
        };
        let mut decks = PartGeometry {
            name: "decks".into(),
            ..Default::default()
        };
        let (x, z, h) = (self.width * 0.5, self.depth * 0.5, self.height);
        let land = 2.8;
        let run = 2. * (x - land);
        let t = 0.22;
        let count = self.storeys as usize;
        let flights = count - 1 + usize::from(self.roof_access);
        let balcony = 2.4;
        for i in 0..=count {
            let y = 0.04 + i as f32 * h;
            solid(&mut decks, [-x, y - t, -z], [x, y, z], 0.);
            let roof = i == count;
            let ceiling = y + if roof { 1. } else { h - t };
            let stairs = i <= flights && flights > 0;
            // All flights ascend in the same direction. Using one strip
            // for opposing flights would pinch headroom at the landing.
            // Cross the room to take the next flight.
            let landing = x - land / 2.;
            let ends = [(-landing, i < flights), (landing, i > 0 && i <= flights)];
            for (front, from, to) in [(true, -z, -z + t), (false, z - t, z)] {
                let mut wall = |a, b, c, d| solid(&mut walls, [a, c, from], [b, d, to], 0.);
                let mut left = -x;
                let openings = if !front && stairs {
                    ends.map(|(centre, enabled)| (centre, 0.95, enabled))
                } else {
                    [(0., self.door * 0.5, front && i == 0), (0., 0., false)]
                };
                for (offset, half, enabled) in openings {
                    if !enabled {
                        continue;
                    }
                    let (l, r) = (offset - half, offset + half);
                    wall(left, l, y, ceiling);
                    if !roof {
                        wall(l, r, y + 2.42, ceiling);
                    }
                    left = r;
                }
                wall(left, x, y, ceiling);
            }
            // Side windows have actual holes, not an alpha texture.
            for dx in [-x, x - t] {
                let mut wall = |a, b, c, d| solid(&mut walls, [dx, c, a], [dx + t, d, b], 0.);
                let end = z - t;
                if !self.windows || roof {
                    wall(-end, end, y, ceiling);
                } else {
                    let w = (z * 0.55).min(2.4);
                    wall(-end, -w, y, ceiling);
                    wall(w, end, y, ceiling);
                    wall(-w, w, y, y + 0.95);
                    wall(-w, w, y + 2.30, ceiling);
                }
            }
            for (centre, enabled) in ends {
                if !enabled {
                    continue;
                }
                let (a, b) = (centre - land * 0.5, centre + land * 0.5);
                solid(&mut decks, [a, y - t, z], [b, y, z + balcony], 0.);
                solid(
                    &mut walls,
                    [a, y, z + balcony - 0.1],
                    [b, y + 0.87, z + balcony],
                    0.,
                );
                let edge = if centre < 0. { a } else { b - 0.1 };
                solid(
                    &mut walls,
                    [edge, y, z],
                    [edge + 0.1, y + 0.87, z + balcony - 0.1],
                    0.,
                );
            }
            if i >= flights {
                continue;
            }
            let base = y;
            let l = -run / 2.;
            let r = run / 2.;
            let slope = h;
            match self.flight {
                Flight::Ramp => solid(&mut decks, [l, base - t, z], [r, base, z + balcony], slope),
                Flight::Stairs => {
                    let n = (h / 0.18).ceil() as usize;
                    for k in 0..n {
                        let top = base + slope * (k + 1) as f32 / n as f32;
                        let a = l + run * k as f32 / n as f32;
                        let b = l + run * (k + 1) as f32 / n as f32;
                        solid(&mut decks, [a, top - 0.32, z], [b, top, z + balcony], 0.);
                    }
                }
            }
            solid(
                &mut walls,
                [l, base - t, z + balcony - 0.1],
                [r, base + 0.87, z + balcony],
                slope,
            );
        }
        let mut scene = Scene {
            name: "house".into(),
            ..Default::default()
        };
        for (geometry, material) in [(walls, &self.wall_material), (decks, &self.slab_material)] {
            scene.parts.push(ScenePart {
                name: geometry.name.clone(),
                object: "house".into(),
                material: Some(scene.materials.len()),
                geometry,
            });
            scene.materials.push(SceneMaterial {
                name: material.trim().into(),
                ..Default::default()
            });
        }
        self.furnishing.append(self, &mut scene);
        Ok(scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wall_uvs_keep_brick_courses_level_on_both_sides_of_each_wall() {
        let scene = Building::lookout().scene().unwrap();
        let walls = &scene.parts[0].geometry;
        let mut sides = [false; 4];
        for ((p, n), uv) in walls
            .positions
            .iter()
            .zip(walls.normals.as_ref().unwrap())
            .zip(walls.uv0.as_ref().unwrap())
        {
            if n[1].abs() > 0.01 {
                continue;
            }
            let side = if n[2] < -0.99 {
                0
            } else if n[2] > 0.99 {
                1
            } else if n[0] < -0.99 {
                2
            } else {
                3
            };
            sides[side] = true;
            let along = [-p[0], p[0], p[2], -p[2]][side];
            assert!((uv[0] * 2. - along).abs() < 1e-4);
            assert!((uv[1] * 2. + p[1]).abs() < 1e-4);
        }
        assert_eq!(sides, [true; 4]);
    }

    #[cfg(feature = "walk")]
    #[test]
    fn both_types_of_flight_connect_the_entrance_to_the_roof() {
        use crate::level::walk::{
            access::AreaMap,
            physics::{Affine, BodySize, Owner, Placed, World, physics_parts},
        };
        use crate::resource::hkx::physics::{Physics, ShapeKind};
        for flight in [Flight::Stairs, Flight::Ramp] {
            let b = Building {
                storeys: 2,
                flight,
                ..Default::default()
            };
            let shapes = b
                .scene()
                .unwrap()
                .parts
                .into_iter()
                .map(|p| {
                    let g = p.geometry;
                    let shape = ShapeKind::SimpleMesh {
                        radius: 0.,
                        welding_type: 6,
                        vertices: g
                            .positions
                            .into_iter()
                            .map(|[x, y, z]| [x, y, z, 0.])
                            .collect(),
                        welding: vec![0; g.triangles.len()],
                        triangles: g.triangles,
                        material_indices: Vec::new(),
                    };
                    (None, shape.into())
                })
                .collect();
            let physics = Physics::fixed(shapes, Vec::new());
            let world = World::new(&[Placed {
                owner: Owner {
                    layer: 0,
                    object: (0, 0),
                    hkx: 1,
                },
                parts: std::sync::Arc::new(physics_parts(&physics, &Affine::IDENTITY)),
                pose: Affine::IDENTITY.rigid().unwrap(),
            }]);
            let body = BodySize {
                step: 0.3,
                ..BodySize::default()
            };
            let graph = crate::level::building_access::route(
                &b,
                [0.; 3],
                crate::resource::simgroup::Guid([3; 16]),
            )
            .unwrap();
            // Trace every link at waist height against the actual triangle
            // mesh, including the transitions through the landing walls.
            for node in &graph.nodes {
                for link in &node.links {
                    let [x, y, z] = node.position;
                    let to = graph.nodes[link.to as usize].position;
                    let d = std::array::from_fn(|i| (to[i] - node.position[i]) / link.length);
                    assert!(
                        world.cast([x, y + 0.9, z], d, link.length).is_none(),
                        "{flight:?} {:?} → {to:?}",
                        node.position
                    );
                }
            }
            let map = AreaMap::explore(&world, &body, [0., 0.04, -3.9], 15., || false);
            for floor in 0..=2 {
                let target = [0., 0.04 + b.height * floor as f32, 0.];
                assert!(
                    map.path(target, 0.35, 0.1, 0.1).is_some(),
                    "{flight:?} floor {floor} after {} cells",
                    map.count()
                );
            }
        }
    }

    #[test]
    fn recipe_is_bounded_and_round_trips() {
        for b in [
            Building::default(),
            Building::lookout(),
            Building::warehouse(),
        ] {
            let json = serde_json::to_string(&b).unwrap();
            let read: Building = serde_json::from_str(&json).unwrap();
            assert_eq!(b, read);
            for part in b.scene().unwrap().parts {
                let g = part.geometry;
                assert_eq!(g.normals.unwrap().len(), g.positions.len());
                assert_eq!(g.uv0.unwrap().len(), g.positions.len());
                assert!(
                    g.triangles
                        .iter()
                        .flatten()
                        .all(|&i| (i as usize) < g.positions.len())
                );
            }
        }
        assert!(
            Building {
                width: f32::NAN,
                ..Default::default()
            }
            .scene()
            .is_err()
        );
        assert!(
            Building {
                storeys: 0,
                ..Default::default()
            }
            .scene()
            .is_err()
        );
    }
}
