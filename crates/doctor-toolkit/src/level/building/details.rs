//! Optional details for the city kits. All coordinates here are local to
//! the house. The open doorway, side exit and rear stair flights keep the
//! original clearances. Repeated pieces using a finish share a draw record.
use super::{Architecture, Building, Facade, V, solid};
use crate::resource::mesh_build::PartGeometry;
use crate::scene::{Scene, SceneMaterial, ScenePart, math::normalize3};

pub(in crate::level) const STEEL: &str = "filler_117_v1_fire_escape_metal01";
pub(in crate::level) const TIN: &str = "corrugated_metal01";
pub(in crate::level) const WOOD: &str = "counter_wood";
const TILE: &str = "water_tower_v1_roof01";
const LIMESTONE: &str = "airport_white_concrete";
const NAVY: &str = "business_015_v1_awningCloth";
const RED: &str = "filler_119_v1_awningCloth";

#[derive(Clone, Default)]
pub(in crate::level) struct Finish(pub Vec<(&'static str, PartGeometry)>);

impl Finish {
    pub(in crate::level) fn mesh(&mut self, material: &'static str) -> &mut PartGeometry {
        let i = self
            .0
            .iter()
            .position(|(name, _)| *name == material)
            .unwrap_or_else(|| {
                self.0.push((material, PartGeometry::default()));
                self.0.len() - 1
            });
        &mut self.0[i].1
    }
    pub(in crate::level) fn bar(&mut self, material: &'static str, lo: V, hi: V) {
        solid(self.mesh(material), lo, hi, 0.);
    }
    pub(in crate::level) fn push(self, scene: &mut Scene, object: &str) {
        for (mat, mut geometry) in self.0 {
            let name = format!("{object}_{}", scene.parts.len());
            geometry.name = name.clone();
            scene.parts.push(ScenePart {
                object: object.into(),
                name,
                material: Some(scene.materials.len()),
                geometry,
            });
            scene.materials.push(SceneMaterial {
                name: mat.into(),
                ..Default::default()
            });
        }
    }

    /// Close a pitched roof with a front and rear gable.
    fn gable(&mut self, material: &'static str, [x, y, z]: V, half: f32, height: f32, depth: f32) {
        let mesh = self.mesh(material);
        for (face, n) in [(z, -1.), (z + depth, 1.)] {
            let k = mesh.positions.len() as u32;
            for [dx, dy] in [[n * half, 0.], [0., height], [-n * half, 0.]] {
                mesh.positions.push([x + dx, y + dy, face]);
                mesh.normals.get_or_insert_default().push([0., 0., n]);
                mesh.uv0.get_or_insert_default().push([dx * 0.5, -dy * 0.5]);
            }
            mesh.triangles.push([k, k + 1, k + 2]);
        }
    }

    /// A tapered post with two end caps. Polygon sides are flat shaded.
    pub(in crate::level) fn post(
        &mut self,
        material: &'static str,
        [x, y, z]: V,
        height: f32,
        radii: [f32; 2],
        sides: usize,
    ) {
        let mesh = self.mesh(material);
        let point = |i: usize, end: usize| {
            let a = std::f32::consts::TAU * (i % sides) as f32 / sides as f32;
            [
                x + a.cos() * radii[end],
                y + height * end as f32,
                z + a.sin() * radii[end],
            ]
        };
        for i in 0..sides {
            let a = std::f32::consts::TAU * (i as f32 + 0.5) / sides as f32;
            let n = normalize3([height * a.cos(), radii[0] - radii[1], height * a.sin()]);
            let k = mesh.positions.len() as u32;
            for (j, h) in [(i, 0), (i, 1), (i + 1, 1), (i + 1, 0)] {
                mesh.positions.push(point(j, h));
                mesh.normals.get_or_insert_default().push(n);
                mesh.uv0
                    .get_or_insert_default()
                    .push([j as f32 / sides as f32 * 3., height * (1 - h) as f32 / 2.]);
            }
            mesh.triangles
                .extend([[k, k + 1, k + 2], [k, k + 2, k + 3]]);
        }
        for end in 0..2 {
            let k = mesh.positions.len() as u32;
            for i in 0..sides {
                let v = point(i, end);
                mesh.positions.push(v);
                mesh.normals.get_or_insert_default().push([
                    0.,
                    if end == 1 { 1. } else { -1. },
                    0.,
                ]);
                mesh.uv0.get_or_insert_default().push([v[0] - x, v[2] - z]);
            }
            for i in 1..sides as u32 - 1 {
                mesh.triangles.push(if end == 1 {
                    [k, k + i + 1, k + i]
                } else {
                    [k, k + i, k + i + 1]
                });
            }
        }
    }

    /// A pitched canvas awning with a scalloped fabric atlas. The top
    /// part of both game textures runs from V=0 to V=0.6.
    pub(in crate::level) fn canopy(&mut self, [x, y, z]: V, half: f32, depth: f32, red: bool) {
        let mesh = self.mesh(if red { RED } else { NAVY });
        let n = mesh.positions.len();
        // Slope from the outer lip down the local X axis. Rotate to the front.
        solid(mesh, [0., 0., -half], [depth, 0.07, half], 0.42);
        for (j, p) in mesh.positions[n..].iter_mut().enumerate() {
            let [u, v, w] = *p;
            *p = [x - w, y + v, z + u];
            let normal = &mut mesh.normals.as_mut().unwrap()[n + j];
            *normal = [-normal[2], normal[1], normal[0]];
            mesh.uv0.as_mut().unwrap()[n + j] = [(half - w) / 2.8, 0.59 - 0.58 * u / depth];
        }
        let n = mesh.positions.len();
        solid(mesh, [x - half, y - 0.15, z], [x + half, y, z + 0.045], 0.);
        for (j, [a, b, c]) in mesh.positions[n..].iter().copied().enumerate() {
            mesh.uv0.as_mut().unwrap()[n + j] =
                [(a - x + half) / 2.8, 0.58 + (y - b) * 0.1 + (c - z) * 0.1];
        }
    }
}

impl Architecture {
    fn industrial(self) -> bool {
        matches!(
            self,
            Self::Port | Self::Foundry | Self::Depot | Self::Workshop
        )
    }
}

impl Building {
    pub(super) fn details(&self, style: Architecture, scene: &mut Scene) {
        use Architecture::*;
        let x = self.width * 0.5;
        let z = self.depth * 0.5;
        let roof = self.height * f32::from(self.storeys) + 0.04;
        let trim = if style.industrial() { STEEL } else { LIMESTONE };
        let mut f = Finish::default();
        for floor in 0..self.storeys {
            let ground = floor == 0;
            let y = 0.04 + f32::from(floor) * self.height;
            if self.facade != Facade::Plain {
                for (l, r, sill, head) in [-x, self.door * 0.5]
                    .into_iter()
                    .flat_map(|start| self.bays(ground, y, start))
                {
                    // Recessed frames and slender transoms. Shopfronts get
                    // tall glazing bars, leaving the central door full width.
                    let centre = (l + r) * 0.5;
                    f.bar(
                        STEEL,
                        [centre - 0.033, sill, -z + 0.06],
                        [centre + 0.033, head, -z + 0.14],
                    );
                    f.bar(
                        STEEL,
                        [l, head - 0.43, -z + 0.055],
                        [r, head - 0.36, -z + 0.15],
                    );
                    f.bar(
                        trim,
                        [l - 0.11, sill - 0.13, -z - 0.12],
                        [r + 0.11, sill, -z],
                    );
                    if ground && matches!(style, Market | Park) {
                        f.canopy(
                            [centre, y + 2.67, -z - 0.91],
                            (r - l) * 0.5 + 0.17,
                            0.92,
                            style == Market,
                        );
                    } else {
                        f.bar(
                            trim,
                            [l - 0.09, head, -z - 0.08],
                            [r + 0.09, head + 0.16, -z],
                        );
                    }
                }
            }
            if self.windows && !(ground && self.vault) {
                let w = (z * 0.55).min(2.4);
                for dx in [-x + 0.1, x - 0.1] {
                    for at in [-w * 0.48, 0., w * 0.48] {
                        f.bar(
                            STEEL,
                            [dx - 0.045, y + 0.95, at - 0.035],
                            [dx + 0.045, y + 2.3, at + 0.035],
                        );
                    }
                    f.bar(STEEL, [dx - 0.05, y + 1.93, -w], [dx + 0.05, y + 2., w]);
                }
            }
        }
        // Keep a full-height passage at both doors. The rear elevation
        // belongs to the staircase and is intentionally kept clear.
        let half = self.door * 0.5;
        for sign in [-1., 1.] {
            let a = sign * (half + 0.16);
            f.bar(trim, [a - 0.15, 0., -z - 0.15], [a + 0.15, 2.52, -z]);
            let p = sign * (x - 0.21);
            f.bar(trim, [p - 0.17, 0., -z - 0.16], [p + 0.17, roof + 0.8, -z]);
        }
        f.bar(
            trim,
            [-half - 0.38, 2.51, -z - 0.23],
            [half + 0.38, 2.74, -z],
        );
        f.bar(
            trim,
            [-x - 0.15, roof + 0.8, -z - 0.25],
            [x + 0.15, roof + 1.12, -z + 0.25],
        );
        f.bar(
            STEEL,
            [-x - 0.16, roof + 0.75, -z - 0.19],
            [x + 0.16, roof + 0.81, -z],
        );
        for a in [-x - 0.11, x - 0.23] {
            f.bar(trim, [a, roof + 1., -z + 0.25], [a + 0.34, roof + 1.11, z]);
        }
        // A shallow lit transom fits under the marquee without reducing
        // the opening or extending the footprint. Its glow is independent
        // of the point light budget of the district.
        let lamp = (half * 0.82).min(1.1);
        f.bar(
            "Lit_sign_static_01_white_bright",
            [-lamp, 2.54, -z - 0.26],
            [lamp, 2.68, -z - 0.226],
        );
        // The last flight arrives on the right, crosses the rear of
        // the roof at Z = depth/2 - 1.5 and reaches its centre.
        let monitor = |f: &mut Finish| {
            if self.roof_access {
                let at = [-x + 1.6, roof, -z + 1.48];
                f.post(STEEL, at, 1.3, [0.65; 2], 8);
                f.post(TIN, [at[0], roof + 1.3, at[2]], 0.24, [0.81, 0.62], 8);
            } else {
                monitor(f, roof, x, z)
            }
        };
        let tank = |f: &mut Finish, sign: f32| {
            if self.roof_access && z < 4. {
                monitor(f);
            } else {
                tower(
                    f,
                    [
                        sign * (x * 0.45).max(2.8),
                        roof,
                        if self.roof_access { -z + 2.2 } else { -0.25 },
                    ],
                );
            }
        };
        match style {
            Market => {
                f.canopy([0., 2.85, -z - 0.97], half + 0.33, 0.98, true);
                monitor(&mut f);
            }
            Depot | Workshop if self.roof_access => {
                monitor(&mut f);
                chimney(&mut f, [x - 1.6, roof, -z + 1.58], 4.8);
            }
            Depot | Workshop => {
                let bays = if style == Depot { 3 } else { 1 };
                let step = (self.width - 0.6) / bays as f32;
                for i in 0..bays {
                    let a = -x + 0.3 + i as f32 * step;
                    let top = roof + 1.18;
                    let rise = (step * 0.24).clamp(0.9, 2.);
                    f.gable(
                        TIN,
                        [a + step * 0.5, top, -z + 0.4],
                        step * 0.5,
                        rise,
                        self.depth - 0.8,
                    );
                    for (left, base, slope) in [(a, top, rise), (a + step * 0.5, top + rise, -rise)]
                    {
                        solid(
                            f.mesh(TIN),
                            [left, base, -z + 0.3],
                            [left + step * 0.5, base + 0.14, z - 0.3],
                            slope,
                        );
                    }
                    f.bar(STEEL, [a, top - 0.19, -z + 0.3], [a + step, top, -z + 0.45]);
                    // A tall chimney identifies the workshop beyond the shed.
                    if style == Workshop {
                        chimney(&mut f, [x - 1.42, roof, z - 1.46], 5.);
                    }
                }
            }
            Foundry => {
                chimney(&mut f, [-x * 0.47, roof, -0.5], 10.);
                chimney(&mut f, [x * 0.47, roof, -0.5], 7.);
            }
            Port => tank(&mut f, 1.),
            Estate => {
                for sign in [-1., 1.] {
                    let u = sign * (half + 0.58);
                    for (base, h, r) in [
                        (0., 0.38, 0.28),
                        (0.38, roof - 0.66, 0.2),
                        (roof - 0.28, 0.28, 0.31),
                    ] {
                        f.post(LIMESTONE, [u, base, -z - 0.31], h, [r; 2], 10);
                    }
                }
                let span = (half + 1.22).max(3.2);
                f.bar(LIMESTONE, [-span, roof, -z - 0.64], [span, roof + 0.34, -z]);
                f.gable(LIMESTONE, [0., roof + 1.12, -z - 0.24], span, 1.39, 0.38);
                for (u, y, slope) in [(-span, roof + 1.15, 1.35), (0., roof + 2.5, -1.35)] {
                    solid(
                        f.mesh(LIMESTONE),
                        [u, y, -z - 0.42],
                        [u + span, y + 0.22, -z + 0.21],
                        slope,
                    );
                }
                monitor(&mut f);
            }
            Square => {
                for j in 0..3 {
                    let span = x * (0.6 - 0.15 * j as f32);
                    let base = roof + 1.1 + j as f32 * 0.48;
                    f.bar(
                        LIMESTONE,
                        [-span, base, -z - 0.2],
                        [span, base + 0.53, -z + 0.31],
                    );
                }
                f.bar(
                    STEEL,
                    [-half - 0.66, 2.78, -z - 0.95],
                    [half + 0.66, 3., -z],
                );
                monitor(&mut f);
            }
            Park | Residential => {
                let n = (self.width / 0.85) as usize;
                for i in 0..n {
                    let a = -x + self.width * (i as f32 + 0.5) / n as f32;
                    f.bar(
                        trim,
                        [a - 0.14, roof + 0.47, -z - 0.17],
                        [a + 0.14, roof + 0.77, -z],
                    );
                }
                if style == Residential && self.storeys >= 3 {
                    tank(&mut f, -1.);
                } else {
                    f.bar(
                        TILE,
                        [x - 1.43, roof, -z + 0.32],
                        [x - 0.58, roof + 2.21, -z + 1.2],
                    );
                    f.bar(
                        STEEL,
                        [x - 1.54, roof + 2.11, -z + 0.21],
                        [x - 0.47, roof + 2.32, -z + 1.31],
                    );
                }
            }
        }
        f.push(scene, "relief");
    }
}

/// Raised skylight on a flat roof.
fn monitor(f: &mut Finish, y: f32, x: f32, z: f32) {
    let a = x * 0.45;
    let d = z * 0.38;
    f.bar(STEEL, [-a, y, -d], [a, y + 1.33, d]);
    f.bar(
        TIN,
        [-a - 0.13, y + 1.33, -d - 0.13],
        [a + 0.13, y + 1.46, d + 0.13],
    );
}

fn chimney(f: &mut Finish, [x, y, z]: V, height: f32) {
    f.post(TILE, [x, y, z], height, [1., 0.62], 12);
    for a in [height - 2.4, height - 1.4, height - 0.32] {
        let r = 1.09 - 0.38 * (a / height);
        f.post(LIMESTONE, [x, y + a, z], 0.32, [r; 2], 12);
    }
}

fn tower(f: &mut Finish, [x, y, z]: V) {
    for a in [x - 0.9, x + 0.9] {
        for b in [z - 0.9, z + 0.9] {
            f.bar(
                STEEL,
                [a - 0.09, y, b - 0.09],
                [a + 0.09, y + 2.13, b + 0.09],
            );
        }
        for (u, slope) in [(0.23, 1.66), (1.89, -1.66)] {
            solid(
                f.mesh(STEEL),
                [x - 0.9, y + u, z + a - x - 0.04],
                [x + 0.9, y + u + 0.12, z + a - x + 0.04],
                slope,
            );
        }
    }
    f.post(STEEL, [x, y + 2., z], 0.19, [1.67; 2], 12);
    f.post(WOOD, [x, y + 2.19, z], 2.96, [1.54; 2], 12);
    for h in [2.28, 3.54, 4.91] {
        f.post(STEEL, [x, y + h, z], 0.12, [1.59; 2], 12);
    }
    f.post(TILE, [x, y + 5.15, z], 0.95, [1.83, 0.1], 12);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relief_keeps_the_entrance_and_the_last_flight_accessible() {
        for style in Architecture::ALL {
            for (width, depth, door) in [(12., 6., 5.), (17., 8., 1.2), (36., 28., 3.)] {
                let b = Building {
                    width,
                    depth,
                    door,
                    storeys: 3,
                    facade: Facade::Shopfront,
                    architecture: Some(style),
                    ..Default::default()
                };
                let scene = b.scene().unwrap();
                let roof = 0.04 + b.height * 3.;
                let z = depth * 0.5;
                let x = width * 0.5;
                let mut count = 0;
                for part in scene.parts.iter().filter(|p| p.object == "relief") {
                    let g = &part.geometry;
                    count += g.triangles.len();
                    assert_eq!(g.normals.as_ref().unwrap().len(), g.positions.len());
                    assert_eq!(g.uv0.as_ref().unwrap().len(), g.positions.len());
                    for t in &g.triangles {
                        let pts = t.map(|i| g.positions[i as usize]);
                        let obstructs = |lo: V, hi: V| {
                            (0..3).all(|k| {
                                pts.iter().any(|p| p[k] > lo[k]) && pts.iter().any(|p| p[k] < hi[k])
                            })
                        };
                        // The open door and its approach. Then the walk from
                        // the stair landing across the roof and to the centre.
                        for (a, b) in [
                            ([-door * 0.5, 0., -z - 1.], [door * 0.5, 2.46, 0.]),
                            ([x - 2., roof, z - 2.1], [x - 0.8, roof + 2., z + 1.]),
                            ([-0.55, roof, z - 2.05], [x - 0.8, roof + 2., z - 0.95]),
                            ([-0.55, roof, -0.55], [0.55, roof + 2., z - 1.5]),
                        ] {
                            assert!(
                                !obstructs(a, b),
                                "{style:?} {width} {depth} {pts:?} hits {a:?} {b:?}"
                            );
                        }
                    }
                }
                assert!((100..4000).contains(&count));
            }
        }
    }
}
