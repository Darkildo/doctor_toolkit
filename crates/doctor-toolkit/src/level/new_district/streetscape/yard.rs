//! Open courtyards. The generator may omit any group which does not
//! fit. A change of architecture must never move a front door or a park.
use super::{DistrictPlan, Point, Rect, Site, Strip, YELLOW};
use crate::level::block::BlockPlan;
use crate::level::building::{
    Architecture,
    details::{STEEL, WOOD},
};
use crate::level::city::parking::{blocks_door, blocks_path, overlaps};
use crate::resource::mesh_build::PartGeometry;
mod industry;

type V = [f32; 3];
const GRASS: &str = "queens_grass_weedy01";
const PAVERS: &str = "queens_cobblestone04";
const STONE: &str = "Concrete_003_dirty_grey_006";

fn area([x, _, z]: V, [w, h]: Point) -> Rect {
    [[x - w, z - h], [x + w, z + h]]
}

/// The leaf materials are two-sided in game. Duplicate reverse faces
/// would fight for depth and leave stripes when viewed obliquely.
fn foliage(m: &mut PartGeometry, [x, y, z]: V, width: f32, height: f32, angle: f32) {
    for i in 0..2 {
        let (s, c) = (angle + i as f32 * std::f32::consts::FRAC_PI_2).sin_cos();
        let k = m.positions.len() as u32;
        for (u, v) in [(0., 1.), (1., 1.), (1., 0.), (0., 0.)] {
            let r = width * (u - 0.5);
            m.positions
                .push([x + r * c, y + height * (1. - v), z + r * s]);
            m.normals.get_or_insert_default().push([-s, 0., c]);
            m.uv0.get_or_insert_default().push([u, v]);
        }
        m.triangles.extend([[k, k + 1, k + 2], [k, k + 2, k + 3]]);
    }
}

impl Site {
    pub(super) fn yard(&mut self, plan: &BlockPlan, d: &DistrictPlan, kit: Architecture) {
        use Architecture::*;
        let s = &plan.spec;
        let y = s.height;
        let [w, h] = s.size;
        let [x, z] = [0, 1].map(|i| s.min[i] + s.size[i] * 0.5);
        let paved = match kit {
            Market => PAVERS,
            Square => "cobblestone01",
            Residential | Estate | Park => GRASS,
            Port | Depot => "queens_parking_asphalt02",
            Foundry | Workshop => "archie_asphalt02",
        };
        let industrial = matches!(kit, Port | Depot | Foundry | Workshop);
        // Keep the walkways as a cross. Split the surfaces into small
        // tiles, as lighting is sampled at vertices in the game.
        let [a, b] = [w * 0.5 - 18., h * 0.5 - 18.];
        let strip = Strip {
            start: [x, z],
            direction: [1., 0.],
            y,
        };
        let path = if industrial { 3.5 } else { 2.8 };
        for i in [-1., 1.] {
            for j in [-1., 1.] {
                let mut u = path;
                while u < a {
                    let end = (u + 9.).min(a);
                    let mut v = path;
                    while v < b {
                        let top = (v + 9.).min(b);
                        if end - u > 0.005 && top - v > 0.005 {
                            let sorted = |a: f32, b: f32| [a.min(b), a.max(b)];
                            self.quad(
                                paved,
                                &strip,
                                sorted(u * i, end * i),
                                sorted(v * j, top * j),
                                0.018,
                            );
                        }
                        v = top;
                    }
                    u = end;
                }
            }
            if industrial {
                let u = path * i;
                self.quad(YELLOW, &strip, [-a, a], [u - 0.05, u + 0.05], 0.027);
                for v in [[-b, -path - 0.1], [path + 0.1, b]] {
                    self.quad(YELLOW, &strip, [u - 0.05, u + 0.05], v, 0.027);
                }
            }
        }

        // Grow outwards in rings so even a sparse small site has its
        // focal point, without unbounded detail on a large custom plot.
        let mut count = 0;
        let mut landmark = false;
        for ring in 0..12 {
            for i in 0..=ring {
                let j = ring - i;
                for (u, v) in [(-1., 1.), (1., -1.), (-1., -1.), (1., 1.)] {
                    let dx = u * (9. + i as f32 * 10.);
                    let dz = v * (8. + j as f32 * 9.);
                    let at = [x + dx, y, z + dz];
                    // Every variant uses a period of 2, 3, 4, 5 or 7.
                    // Reduce before narrowing so 32-bit and 64-bit previews
                    // agree and seeds up to u64::MAX leave room for offsets.
                    let variant = (s.seed % 420) as usize + count * 5 + ring * 3;
                    let anchor = !landmark && matches!(kit, Port | Foundry | Square);
                    let space = match kit {
                        Port if anchor => [6.1, 3.8],
                        Foundry if anchor => [4.9, 3.7],
                        Port | Depot | Foundry | Workshop => [3.6, 2.95],
                        Market => [3.65, 2.8],
                        _ => [3.2, 3.2],
                    };
                    if dx.abs() + space[0] > a - 2. || dz.abs() + space[1] > b - 2. {
                        continue;
                    }
                    let safe = area(at, space.map(|r| r + 1.6));
                    if self.occupied.iter().any(|r| overlaps(safe, *r))
                        || blocks_door(safe, plan)
                        || blocks_path(safe, d)
                    {
                        continue;
                    }
                    match kit {
                        Port if anchor => self.crane(at),
                        Foundry if anchor => self.furnace(at),
                        Square if anchor => self.clock(at),
                        Port | Foundry | Depot | Workshop => self.cargo(at, variant),
                        Market if count % 4 != 3 => self.stall(at, variant),
                        _ => self.garden(at, variant),
                    }
                    count += 1;
                    landmark = true;
                    if count >= 36 {
                        return;
                    }
                }
            }
        }
    }

    fn garden(&mut self, [x, y, z]: V, variant: usize) {
        let base = [x, y, z];
        let planter = area(base, [1.75, 1.35]);
        let f = &mut self.structures;
        f.bar(
            STONE,
            [x - 1.75, y, z - 1.35],
            [x + 1.75, y + 0.32, z + 1.35],
        );
        f.bar(
            GRASS,
            [x - 1.62, y + 0.32, z - 1.22],
            [x + 1.62, y + 0.37, z + 1.22],
        );
        let scale = 0.82 + (variant % 7) as f32 * 0.043;
        // Both cutouts include their own trunks. The game trunk shader
        // places a separate mesh relative to a tree pivot and would move
        // it away from the crown on a shared district mesh.
        let card = if variant & 1 == 0 {
            "tree_generic04_card"
        } else {
            "tree_generic05_card"
        };
        foliage(
            f.mesh(card),
            [x, y + 0.29, z],
            6.1 * scale,
            8.2 * scale,
            (variant % 5) as f32 * 0.28,
        );
        for dx in [-1.12, -0.61, 0.58, 1.13] {
            for dz in [-0.74, 0.74] {
                foliage(
                    f.mesh("grass_tallthick02"),
                    [x + dx, y + 0.36, z + dz],
                    0.88,
                    0.65,
                    dx * dz,
                );
            }
        }
        self.occupied.push(planter);
        self.collider([x - 1.75, y, z - 1.35], [x + 1.75, y + 0.37, z + 1.35]);
        self.collider([x - 0.16, y + 0.37, z - 0.16], [x + 0.16, y + 5., z + 0.16]);
        let side = if variant & 1 == 0 { 1. } else { -1. };
        self.bench([x, y, z + 2. * side], side);
        if variant.is_multiple_of(3) {
            let pole = [x + 2.55, y, z - 1.9 * side];
            self.lamp(pole);
            self.collider(
                [pole[0] - 0.13, y, pole[2] - 0.13],
                [pole[0] + 0.13, y + 1.07, pole[2] + 0.13],
            );
            self.occupied.push(area(pole, [0.2; 2]));
        }
    }

    fn bench(&mut self, [x, y, z]: V, side: f32) {
        let f = &mut self.structures;
        let back = z - side * 0.26;
        for dx in [-0.82, 0.82] {
            f.bar(
                STEEL,
                [x + dx - 0.045, y, z - 0.25],
                [x + dx + 0.045, y + 0.44, z + 0.25],
            );
            f.bar(
                STEEL,
                [x + dx - 0.045, y + 0.44, back - 0.045],
                [x + dx + 0.045, y + 0.95, back + 0.045],
            );
        }
        for i in 0..3 {
            let t = z - 0.27 + i as f32 * 0.185;
            f.bar(
                WOOD,
                [x - 1.05, y + 0.44, t],
                [x + 1.05, y + 0.51, t + 0.165],
            );
        }
        for h in [0.61, 0.8] {
            f.bar(
                WOOD,
                [x - 1.05, y + h, back - 0.05],
                [x + 1.05, y + h + 0.16, back + 0.05],
            );
        }
        self.collider([x - 1.05, y, z - 0.31], [x + 1.05, y + 0.51, z + 0.31]);
        self.collider(
            [x - 1.05, y + 0.51, back - 0.05],
            [x + 1.05, y + 0.96, back + 0.05],
        );
        self.occupied.push(area([x, y, z], [1.05, 0.31]));
    }

    fn stall(&mut self, [x, y, z]: V, variant: usize) {
        let f = &mut self.structures;
        // Awnings share the same atlas as shop windows. Back-to-back
        // pitches provide shelter above real counters, clear on both sides.
        f.canopy([x, y + 2.42, z - 1.4], 3., 1.4, variant & 1 == 0);
        let mat = if variant & 1 == 0 {
            "filler_119_v1_awningCloth"
        } else {
            "business_015_v1_awningCloth"
        };
        let start = f.mesh(mat).positions.len();
        f.canopy([x, y + 2.42, z - 1.4], 3., 1.4, variant & 1 == 0);
        let m = f.mesh(mat);
        for p in &mut m.positions[start..] {
            p[0] = x * 2. - p[0];
            p[2] = z * 2. - p[2];
        }
        for n in &mut m.normals.as_mut().unwrap()[start..] {
            n[0] *= -1.;
            n[2] *= -1.;
        }
        for dx in [-2.64, 2.64] {
            for dz in [-1., 1.] {
                f.bar(
                    STEEL,
                    [x + dx - 0.05, y, z + dz - 0.05],
                    [x + dx + 0.05, y + 2.55, z + dz + 0.05],
                );
            }
        }
        f.bar(
            "bench_park_wood01",
            [x - 2.75, y, z - 1.1],
            [x + 2.75, y + 0.86, z + 1.1],
        );
        f.bar(
            WOOD,
            [x - 2.82, y + 0.86, z - 1.16],
            [x + 2.82, y + 0.94, z + 1.16],
        );
        for i in 0..5 {
            let u = x - 2.1 + i as f32 * 1.05;
            for dz in [-0.53, 0.53] {
                f.bar(
                    "bench_park_wood01",
                    [u - 0.48, y + 0.94, z + dz - 0.48],
                    [u + 0.48, y + 1.08, z + dz + 0.48],
                );
                let m = f.mesh("foodtrays_food");
                let k = m.positions.len() as u32;
                let tx = 0.5 * (i % 2) as f32;
                let tz = if dz < 0. { 0. } else { 0.5 };
                for (a, b) in [(-1., -1.), (-1., 1.), (1., 1.), (1., -1.)] {
                    m.positions
                        .push([u + a * 0.43, y + 1.085, z + dz + b * 0.43]);
                    m.normals.get_or_insert_default().push([0., 1., 0.]);
                    m.uv0
                        .get_or_insert_default()
                        .push([tx + 0.25 + a * 0.244, tz + 0.25 + b * 0.244]);
                }
                m.triangles.extend([[k, k + 1, k + 2], [k, k + 2, k + 3]]);
            }
        }
        self.collider([x - 2.8, y, z - 1.15], [x + 2.8, y + 1.08, z + 1.15]);
        self.collider([x - 3., y + 2.4, z - 1.4], [x + 3., y + 2.8, z + 1.4]);
        self.occupied.push(area([x, y, z], [2.8, 1.15]));
    }

    fn clock(&mut self, [x, y, z]: V) {
        let f = &mut self.structures;
        f.bar(
            "filler_117_v1_brick_01",
            [x - 1.45, y, z - 1.45],
            [x + 1.45, y + 11., z + 1.45],
        );
        for (base, half, h) in [
            (0., 2.15, 0.45),
            (0.45, 1.86, 0.6),
            (10.2, 1.79, 0.7),
            (14.6, 2.24, 0.31),
        ] {
            f.bar(
                STONE,
                [x - half, y + base, z - half],
                [x + half, y + base + h, z + half],
            );
        }
        f.bar(
            STEEL,
            [x - 1.86, y + 10.9, z - 1.86],
            [x + 1.86, y + 14.6, z + 1.86],
        );
        f.post(
            "water_tower_v1_roof01",
            [x, y + 14.91, z],
            4.6,
            [2.52, 0.27],
            8,
        );
        f.post(YELLOW, [x, y + 19.51, z], 1.4, [0.16, 0.026], 8);
        for sign in [-1., 1.] {
            for k in [0, 2] {
                let mut v = [x, y + 12.75, z];
                v[k] += sign * 1.86;
                let across = 2 - k;
                let box_at = |u: f32, h: f32, d: f32, w: f32, r: f32| {
                    let mut p = v;
                    p[across] += if k == 0 { -sign * u } else { sign * u };
                    p[1] += h;
                    p[k] += sign * d;
                    let mut ext = [0.036, r, 0.036];
                    ext[across] = w;
                    (
                        std::array::from_fn(|i| p[i] - ext[i]),
                        std::array::from_fn(|i| p[i] + ext[i]),
                    )
                };
                let (lo, hi) = box_at(0., 0., 0.03, 1.45, 1.45);
                f.bar("airport_white_concrete", lo, hi);
                for i in 0..12 {
                    let (s, c) = (i as f32 * std::f32::consts::TAU / 12.).sin_cos();
                    let (lo, hi) = box_at(s * 1.23, c * 1.23, 0.075, 0.058, 0.058);
                    f.bar(STEEL, lo, hi);
                }
                for (u, v, w, h) in [(0., 0.47, 0.046, 0.53), (-0.4, 0., 0.43, 0.07)] {
                    let (lo, hi) = box_at(u, v, 0.13, w, h);
                    f.bar(STEEL, lo, hi);
                }
            }
        }
        self.collider([x - 2.15, y, z - 2.15], [x + 2.15, y + 1., z + 2.15]);
        self.collider(
            [x - 1.45, y + 1., z - 1.45],
            [x + 1.45, y + 14.91, z + 1.45],
        );
        self.occupied.push(area([x, y, z], [2.15; 2]));
    }
}

#[test]
fn brooklyn_courtyards_fit_between_entrances_and_both_street_networks() {
    use crate::level::{block::generate, city::Project};
    for spec in Project::brooklyn().unwrap().blocks {
        let Some(kit) = spec.streetscape else {
            continue;
        };
        let plan = generate(&spec).unwrap();
        let d = plan.district().unwrap();
        let mut site = Site {
            occupied: plan.lots.iter().map(|l| l.bounds()).collect(),
            ..Default::default()
        };
        site.yard(&plan, &d, kit);
        let yard = &site.occupied[plan.lots.len()..];
        if matches!(
            spec.id.as_str(),
            "bk_market" | "bk_square" | "bk_park" | "bk_port" | "bk_foundry" | "bk_yard"
        ) {
            assert!(!yard.is_empty(), "{}", spec.id);
            let peak = site
                .structures
                .0
                .iter()
                .flat_map(|(_, m)| &m.positions)
                .map(|p| p[1] - spec.height)
                .fold(0., f32::max);
            assert!(
                peak > match spec.id.as_str() {
                    "bk_square" | "bk_port" | "bk_foundry" => 19.,
                    "bk_park" => 6.,
                    _ => 2.,
                },
                "{}: {peak}",
                spec.id
            );
        }
        for r in yard {
            assert!(!blocks_door(*r, &plan) && !blocks_path(*r, &d));
            for (k, (lo, hi)) in r[0].into_iter().zip(r[1]).enumerate() {
                let centre = spec.min[k] + 0.5 * spec.size[k];
                assert!(lo >= spec.min[k] + 20. && hi <= spec.min[k] + spec.size[k] - 20.);
                assert!(hi < centre - 3. || lo > centre + 3.);
            }
        }
        for (_, m) in site.structures.0.iter().chain(&site.paint) {
            assert_eq!(m.positions.len(), m.normals.as_ref().unwrap().len());
            assert_eq!(m.positions.len(), m.uv0.as_ref().unwrap().len());
            assert!(m.positions.len() < 60_000);
            for t in &m.triangles {
                let [a, b, c] = t.map(|i| m.positions[i as usize]);
                assert!(a != b && b != c && a != c, "{} {a:?} {b:?} {c:?}", spec.id);
            }
        }
    }
}

#[test]
fn maximum_site_keeps_each_draw_in_a_sixteen_bit_vertex_buffer() {
    use crate::level::block::{BlockSpec, generate};
    for kit in Architecture::ALL {
        let spec = BlockSpec {
            size: [300., 300.],
            seed: u64::MAX,
            density: 0,
            businesses: 0,
            streetscape: Some(kit),
            ..Default::default()
        };
        let plan = generate(&spec).unwrap();
        let d = plan.district().unwrap();
        let site = Site::new(&plan, &d, &Default::default(), vec![]);
        for (mat, m) in site.structures.0.iter().chain(&site.paint) {
            assert!(
                m.positions.len() < 60_000,
                "{kit:?} {mat}: {}",
                m.positions.len()
            );
        }
        assert!(site.collision.positions.len() < 60_000);
        assert!(site.lights.len() <= 10);
    }
}
