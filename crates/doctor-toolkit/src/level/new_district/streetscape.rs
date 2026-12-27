//! Paint and kerbs on the generator's flat perimeter street. The HUD,
//! Don's View, navigation and vehicle collision use the original land.
//! In particular a painted crossing must not create a second road surface.
mod bridge;
mod shore;
mod yard;
use super::{DistrictPlan, land::road_lift};
use crate::level::building::{details::Finish, solid};
use crate::level::{block::BlockPlan, block_apply::Surroundings};
use crate::resource::{graph::road::ParkingPlace, mesh_build::PartGeometry};
use crate::scene::{Scene, SceneMaterial, ScenePart};

type Point = [f32; 2];
type Rect = [Point; 2];

const WHITE: &str = "queens_roadlines_white_01";
const YELLOW: &str = "LuciousEntVenue_yellowmark";
const KERB: &str = "queens_sidewalk01";
const PARKING: &str = "queens_parking_asphalt02";
const GUTTER: &str = "queens_road_gravel01";

#[derive(Default)]
pub(in crate::level) struct Site {
    pub(in crate::level) occupied: Vec<Rect>,
    pub(super) buildings: super::map::Buildings,
    // One draw for all the paint of the same colour, even across junctions.
    structures: Finish,
    collision: PartGeometry,
    pub(super) lights: Vec<[f32; 3]>,
    paint: Vec<(&'static str, PartGeometry)>,
}

/// Local X is along the street, Z towards its left. Positive elevations
/// are just the separation of decals from the driving surface.
struct Strip {
    start: Point,
    direction: Point,
    y: f32,
}

impl Strip {
    fn point(&self, x: f32, z: f32, lift: f32) -> [f32; 3] {
        let [a, b] = self.direction;
        [
            self.start[0] + a * x - b * z,
            self.y + lift,
            self.start[1] + b * x + a * z,
        ]
    }
}

impl Site {
    pub(in crate::level) fn new(
        plan: &BlockPlan,
        district: &DistrictPlan,
        surroundings: &Surroundings,
        occupied: Vec<Rect>,
    ) -> Self {
        let mut site = Self {
            occupied,
            ..Default::default()
        };
        if let Some(kit) = plan.spec.streetscape {
            site.buildings = super::map::Buildings::of(plan);
            site.roads(district, plan.spec.height);
            site.yard(plan, district, kit);
            site.shore(&plan.spec, district, surroundings);
            // Reserve part of the existing ten lights for the actual
            // business entrances. Keep a share for public space even
            // if every building is a shop.
            let doors = plan
                .lots
                .iter()
                .filter(|l| l.business && l.building.architecture.is_some())
                .take(4)
                .map(|l| {
                    let [x, y, z] = l.entrance();
                    let [dx, dz] = l.facing.direction();
                    [x + 1.18 * dx, y + 2.48, z + 1.18 * dz]
                })
                .collect::<Vec<_>>();
            let count = site.lights.len().min(10 - doors.len());
            site.lights = (0..count)
                .map(|i| site.lights[i * site.lights.len() / count])
                .chain(doors)
                .collect();
            for p in surroundings.parking {
                site.park(p, plan.spec.height);
            }
        }
        site
    }

    pub(in crate::level) fn visible_triangles(&self) -> usize {
        self.structures
            .0
            .iter()
            .chain(&self.paint)
            .map(|(_, m)| m.triangles.len())
            .sum()
    }
    pub(super) fn dressed(&self) -> bool {
        !self.paint.is_empty()
    }

    fn collider(&mut self, lo: [f32; 3], hi: [f32; 3]) {
        solid(&mut self.collision, lo, hi, 0.);
    }

    fn quad(
        &mut self,
        material: &'static str,
        strip: &Strip,
        along: [f32; 2],
        across: [f32; 2],
        lift: f32,
    ) {
        let idx = self
            .paint
            .iter()
            .position(|(name, _)| *name == material)
            .unwrap_or_else(|| {
                let i = self.paint.len();
                self.paint.push((
                    material,
                    PartGeometry {
                        name: format!("pavement_{i}"),
                        ..Default::default()
                    },
                ));
                i
            });
        let mesh = &mut self.paint[idx].1;
        let [a, b] = along;
        let [l, r] = across;
        let i = mesh.positions.len() as u32;
        for (x, z) in [(a, l), (a, r), (b, r), (b, l)] {
            mesh.positions.push(strip.point(x, z, lift));
            mesh.normals.get_or_insert_default().push([0., 1., 0.]);
            // The first rows of the native paving atlas show the raised lip.
            let uv = if material == KERB {
                [(x - a) / 2., (z - l) / (r - l) * 0.32]
            } else {
                [(x - a) / 3., (z - l) / 3.]
            };
            mesh.uv0.get_or_insert_default().push(uv);
        }
        mesh.triangles
            .extend([[i, i + 1, i + 2], [i, i + 2, i + 3]]);
    }

    fn roads(&mut self, district: &DistrictPlan, y: f32) {
        for (r, road) in district.roads.iter().enumerate() {
            for ([x, z], [end_x, end_z]) in road.stretches() {
                let (dx, dz) = (end_x - x, end_z - z);
                let length = dx.hypot(dz);
                let half = road.width() * 0.5;
                // Stop at junctions, including the short spurs across a seam.
                if length < 2. * half + 1. {
                    continue;
                }
                let s = Strip {
                    start: [x, z],
                    direction: [dx / length, dz / length],
                    y: y + road_lift(r),
                };
                let edge = [half + 0.1, length - half - 0.1];
                for sign in [-1., 1.] {
                    let center = sign * (half - 0.20);
                    self.quad(GUTTER, &s, edge, [center - 0.20, center + 0.20], 0.014);
                    let center = sign * (half + 0.19);
                    self.quad(KERB, &s, edge, [center - 0.19, center + 0.19], 0.021);
                    let center = sign * (half - 0.52);
                    self.quad(WHITE, &s, edge, [center - 0.05, center + 0.05], 0.016);
                }
                if length < 2. * half + 9. {
                    continue;
                }
                for end in [half + 1.65, length - half - 1.65] {
                    let bars = ((road.width() - 0.7) / 0.82).floor() as i32;
                    for i in 0..bars {
                        let z = (i as f32 - (bars - 1) as f32 * 0.5) * 0.82;
                        self.quad(WHITE, &s, [end - 1., end + 1.], [z - 0.21, z + 0.21], 0.017);
                    }
                }
                // A short solid centre line before each crossing, dashes
                // between. Fit whole dashes to each straight part.
                let start = half + 3.1;
                let span = length - 2. * start;
                let n = (span / 6.).round().max(1.) as usize;
                let step = span / n as f32;
                for i in 0..n {
                    let a = start + i as f32 * step;
                    let b = if i + 1 == n {
                        a + step
                    } else {
                        a + step * 0.52
                    };
                    self.quad(YELLOW, &s, [a, b], [-0.09, 0.09], 0.016);
                }
            }
        }
    }

    fn park(&mut self, p: &ParkingPlace, y: f32) {
        let [x, _, z] = p.position;
        let (a, b) = p.heading.to_radians().sin_cos();
        let s = Strip {
            start: [x, z],
            direction: [a, b],
            y,
        };
        self.quad(PARKING, &s, [-3.25, 3.25], [-1.5, 1.5], 0.019);
        for across in [[-1.43, -1.32], [1.32, 1.43]] {
            self.quad(WHITE, &s, [-3.15, 3.15], across, 0.036);
        }
        for along in [[-3.15, -3.04], [3.04, 3.15]] {
            self.quad(WHITE, &s, along, [-1.32, 1.32], 0.036);
        }
    }

    pub(in crate::level) fn apply(&self, scene: &mut Scene, origin: [f32; 3]) {
        if self.paint.is_empty() {
            return;
        }
        // The importer recognises @collision as a non-rendered mesh.
        let original = scene.parts.len();
        for i in 0..original {
            let mut part = scene.parts[i].clone();
            part.object = "ground@collision".into();
            part.name = format!("solid_{i}");
            scene.parts.push(part);
        }
        let visible = scene.parts.len();
        if !self.collision.triangles.is_empty() {
            scene.parts.push(ScenePart {
                name: "street_furniture".into(),
                object: "ground@collision".into(),
                material: None,
                geometry: self.collision.clone(),
            });
        }
        self.structures.clone().push(scene, "waterfront");
        for (name, mesh) in &self.paint {
            let geometry = mesh.clone();
            scene.parts.push(ScenePart {
                name: geometry.name.clone(),
                object: "paint".into(),
                material: Some(scene.materials.len()),
                geometry,
            });
            scene.materials.push(SceneMaterial {
                name: name.to_string(),
                ..Default::default()
            });
        }
        for part in &mut scene.parts[visible..] {
            for p in &mut part.geometry.positions {
                *p = std::array::from_fn(|k| p[k] - origin[k]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::{
        block::{BlockSpec, generate},
        building::Architecture,
    };

    #[test]
    fn street_paint_faces_up_and_is_excluded_from_car_collision() {
        let plan = generate(&BlockSpec {
            streetscape: Some(Architecture::Market),
            ..Default::default()
        })
        .unwrap();
        let d = plan.district().unwrap();
        let land = d.build_land().unwrap();
        let mut scene = land
            .scene("demo", [0.; 3], |s| s.slug().to_owned())
            .unwrap();
        let count = scene.parts.len();
        let p = ParkingPlace {
            position: [-490., 6.2, 76.],
            heading: 90.,
        };
        let site = Site::new(
            &plan,
            &d,
            &Surroundings {
                parking: &[p],
                ..Default::default()
            },
            vec![],
        );
        site.apply(&mut scene, [0.; 3]);
        assert_eq!(
            scene.parts.iter().filter(|p| p.object == "paint").count(),
            6
        );
        assert!(scene.parts.iter().any(|p| p.object == "waterfront"));
        assert!((1..=10).contains(&site.lights.len()));
        for i in 0..count {
            let a = &scene.parts[i];
            let b = &scene.parts[i + count];
            assert_eq!(a.geometry.positions, b.geometry.positions);
            assert_eq!(a.geometry.triangles, b.geometry.triangles);
            assert_eq!(b.object, "ground@collision");
        }
        for (_, mesh) in &site.paint {
            assert!(mesh.positions.len() < 10_000);
            for tri in &mesh.triangles {
                let [a, b, c] = tri.map(|k| mesh.positions[k as usize]);
                assert!((b[2] - a[2]) * (c[0] - a[0]) > (b[0] - a[0]) * (c[2] - a[2]));
            }
        }
    }
}
