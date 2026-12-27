//! A compact building recipe. All surfaces and openings belong to one
//! mesh, so triangle collision and the visible shell agree. Local Y is up,
//! the front entrance faces −Z and the external flights are on +Z.
use crate::resource::mesh_build::PartGeometry;
use crate::scene::{Scene, SceneMaterial, ScenePart, math::normalize3};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

pub(super) mod details;
pub(super) mod sign;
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

/// Street elevation, independent of the side windows. Older saved houses
/// had no front openings besides the door.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Facade {
    #[default]
    Plain,
    Windows,
    Shopfront,
}

/// Optional district-kit details. Stored on each shell so pinning a building
/// keeps its appearance even if the rest of the block changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Architecture {
    Market,
    Depot,
    Square,
    Park,
    Port,
    Foundry,
    Residential,
    Workshop,
    Estate,
}

impl Architecture {
    pub const ALL: [Self; 9] = [
        Self::Market,
        Self::Depot,
        Self::Square,
        Self::Park,
        Self::Port,
        Self::Foundry,
        Self::Residential,
        Self::Workshop,
        Self::Estate,
    ];
}

/// Tiling wall materials found in the base game.
pub const WALL_MATERIALS: [&str; 3] = [
    "filler_117_v1_brick_01",
    "Brick_002_dirty_grey_005",
    "Stucco_plain_001_Grey_001",
];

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
    #[serde(default)]
    pub facade: Facade,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<Architecture>,
    /// Original block lettering. Empty keeps the cornice clear.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sign: String,
    /// Open strong room on the ground floor with an emergency exit
    /// on the opposite side. No story triggers or NPCs are implied.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vault: bool,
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
            facade: Facade::Windows,
            architecture: None,
            sign: String::new(),
            vault: false,
            roof_access: true,
            flight: Flight::Ramp,
            wall_material: WALL_MATERIALS[0].into(),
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

/// Split a side or rear wall into solid piers and high openings.
/// Both the visible and collision meshes use the same strips. A single
/// 2.7 m minimum bay guarantees solid jambs on both edges.
fn windows(
    wall: &mut impl FnMut(f32, f32, f32, f32),
    left: f32,
    right: f32,
    floor: f32,
    ceiling: f32,
) {
    if right - left < 2.7 {
        wall(left, right, floor, ceiling);
        return;
    }
    let count = ((right - left) / 4.7).round().clamp(1., 6.) as usize;
    let pitch = (right - left) / count as f32;
    let half = (pitch * 0.29).min(1.37);
    let mut cursor = left;
    for i in 0..count {
        let c = left + pitch * (i as f32 + 0.5);
        let (a, b) = (c - half, c + half);
        wall(cursor, a, floor, ceiling);
        wall(a, b, floor, floor + 1.23);
        wall(a, b, floor + 2.30, ceiling);
        wall(c - 0.058, c + 0.058, floor + 1.23, floor + 2.30);
        cursor = b;
    }
    wall(cursor, right, floor, ceiling);
}

impl Building {
    pub fn warehouse() -> Self {
        Self {
            width: 24.,
            depth: 18.,
            door: 5.,
            height: 4.,
            windows: false,
            facade: Facade::Plain,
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

    pub fn valid_sign(&self) -> bool {
        sign::allowed(&self.sign)
    }

    pub fn valid(&self) -> bool {
        (12.0..=36.0).contains(&self.width)
            && (6.0..=28.0).contains(&self.depth)
            && (1..=4).contains(&self.storeys)
            && (3.0..=4.0).contains(&self.height)
            && (1.2..=5.).contains(&self.door)
            && (!self.vault || self.depth >= 10.)
            && self.valid_sign()
            && self.furnishing.fits(self)
            && [&self.wall_material, &self.slab_material]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
    }

    /// One half of the elevation, shared by openings and their frames.
    fn bays(&self, ground: bool, y: f32, start: f32) -> impl Iterator<Item = (f32, f32, f32, f32)> {
        let shop = ground && self.facade == Facade::Shopfront;
        let x = self.width * 0.5;
        let half = self.door * 0.5;
        let span = x - half;
        let bays = (span / if shop { 4.5 } else { 3. }).round().max(1.) as usize;
        let pitch = span / bays as f32;
        let width = if shop {
            pitch - 0.84
        } else {
            (pitch * 0.55).min(1.7)
        };
        let sill = y + if shop { 0.53 } else { 0.96 };
        let head = y + if shop { 2.42 } else { 2.30 };
        (0..bays).map(move |k| {
            let centre = start + (k as f32 + 0.5) * pitch;
            (centre - width * 0.5, centre + width * 0.5, sill, head)
        })
    }

    /// Lay out matching bays on either side of the door. Sills and lintels
    /// are solid, in the slab material. Everything stays within the wall
    /// thickness so the block footprint and entrance clearance still hold.
    fn frontage(
        &self,
        walls: &mut PartGeometry,
        decks: &mut PartGeometry,
        ground: bool,
        y: f32,
        t: f32,
    ) {
        let x = self.width * 0.5;
        let z = -self.depth * 0.5;
        let top = y + self.height - t;
        let half = self.door * 0.5;
        let span = x - half;
        let panel = |mesh: &mut PartGeometry, a, b, low, high| {
            solid(mesh, [a, low, z], [b, high, z + t], 0.);
        };
        panel(walls, -half, half, if ground { y + 2.42 } else { y }, top);
        for start in [-x, half] {
            let mut cursor = start;
            for (l, r, sill, head) in self.bays(ground, y, start) {
                panel(walls, cursor, l, y, top);
                panel(walls, l, r, y, sill - 0.12);
                panel(decks, l, r, sill - 0.12, sill);
                panel(decks, l, r, head, head + 0.15);
                panel(walls, l, r, head + 0.15, top);
                cursor = r;
            }
            panel(walls, cursor, start + span, y, top);
        }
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
            let kit_windows =
                self.architecture.is_some() && self.windows && !roof && !(self.vault && i == 0);
            for (front, from, to) in [(true, -z, -z + t), (false, z - t, z)] {
                if front && !roof && self.facade != Facade::Plain {
                    self.frontage(&mut walls, &mut decks, i == 0, y, t);
                    continue;
                }
                let mut wall = |a, b, c, d| {
                    let mut panel = |a, b, c, d| solid(&mut walls, [a, c, from], [b, d, to], 0.);
                    if !front && kit_windows && c == y {
                        windows(&mut panel, a, b, c, d);
                    } else {
                        panel(a, b, c, d);
                    }
                };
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
                if self.vault && i == 0 && dx > 0. {
                    wall(-end, -1., y, ceiling);
                    wall(1., end, y, ceiling);
                    wall(-1., 1., y + 2.42, ceiling);
                } else if !self.windows || roof || (self.vault && i == 0) {
                    wall(-end, end, y, ceiling);
                } else {
                    let w = (z * 0.55).min(2.4);
                    if kit_windows {
                        windows(&mut wall, -end, -w, y, ceiling);
                        windows(&mut wall, w, end, y, ceiling);
                    } else {
                        wall(-end, -w, y, ceiling);
                        wall(w, end, y, ceiling);
                    }
                    wall(-w, w, y, y + 0.95);
                    wall(-w, w, y + 2.30, ceiling);
                }
            }
            if self.vault && i == 0 {
                // Three concrete partitions. A 2 m wide opening faces
                // the unobstructed route from the lobby to the side exit.
                for side in [-2., 2. - t] {
                    solid(
                        &mut decks,
                        [-x + t, y, side],
                        [-2. - t, ceiling, side + t],
                        0.,
                    );
                }
                for (a, b, base) in [(-2., -1., y), (1., 2., y), (-1., 1., y + 2.42)] {
                    solid(&mut decks, [-2. - t, base, a], [-2., ceiling, b], 0.);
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
        if let Some(style) = self.architecture {
            self.details(style, &mut scene);
        }
        self.sign(&mut scene);
        Ok(scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_window_runs_do_not_change_the_shell_or_make_second_doors() {
        let run = |length: f32| {
            let mut pieces = vec![];
            windows(
                &mut |l, r, b, t| pieces.push([l, r, b, t]),
                0.,
                length,
                0.,
                3.2,
            );
            pieces
        };
        assert_eq!(run(2.5), [[0., 2.5, 0., 3.2]]);
        for length in [2.7, 6., 12., 16.8, 36.] {
            let pieces = run(length);
            assert!(pieces.iter().all(|[l, r, b, t]| *l >= 0.
                && r > l
                && *r <= length
                && *b >= 0.
                && t > b
                && *t <= 3.2));
            let solid = |x: f32, y: f32| {
                pieces
                    .iter()
                    .any(|[a, b, c, d]| *a <= x && x <= *b && *c <= y && y <= *d)
            };
            let across = || (0..=100).map(|i| i as f32 * 0.01 * length);
            assert!(across().all(|x| solid(x, 0.7) && solid(x, 2.4)));
            assert!(across().any(|x| !solid(x, 1.8)));
        }
        let shell = Building {
            width: 24.,
            depth: 18.,
            storeys: 1,
            roof_access: false,
            windows: true,
            ..Default::default()
        };
        let triangles = |b: &Building| b.scene().unwrap().parts[0].geometry.triangles.len();
        let detailed = Building {
            architecture: Some(Architecture::Workshop),
            ..shell.clone()
        };
        assert!(triangles(&detailed) > triangles(&shell));
        let bank = Building {
            vault: true,
            ..shell
        };
        assert_eq!(
            triangles(&bank),
            triangles(&Building {
                vault: true,
                ..detailed
            })
        );
    }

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
    fn frontage_leaves_door_and_windows_open_in_the_collision_geometry() {
        for facade in [Facade::Plain, Facade::Windows, Facade::Shopfront] {
            let house = Building {
                facade,
                width: 12.,
                height: 3.,
                door: 5.,
                storeys: 2,
                ..Building::default()
            };
            let scene = house.scene().unwrap();
            let blocked = |x: f32, y: f32| {
                scene.parts.iter().any(|part| {
                    part.geometry.positions.chunks_exact(4).any(|q| {
                        let within = |a: usize, v: f32| {
                            q.iter().any(|p| p[a] < v) && q.iter().any(|p| p[a] > v)
                        };
                        q.iter().all(|p| p[2] == -4.) && within(0, x) && within(1, y)
                    })
                })
            };
            assert!(!blocked(0., 2.3));
            assert!(blocked(0., 2.6));
            assert!(blocked(0., 4.7));
            assert_eq!(blocked(4.25, 1.4), facade == Facade::Plain);
            assert_eq!(blocked(4.25, 0.8), facade != Facade::Shopfront);
            assert_eq!(blocked(-4.25, 4.4), facade == Facade::Plain);
            assert!(blocked(-4.25, 3.8));
            for part in &scene.parts {
                let g = &part.geometry;
                for face in &g.triangles {
                    let [a, b, c] = face.map(|i| g.positions[i as usize]);
                    assert!(a != b && b != c && c != a);
                }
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
