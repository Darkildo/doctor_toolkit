//! Cargo and heavy industry. Keep the structures in a single draw per
//! finish. Containers use the broad side and end-door regions of the
//! original Kings County cargo textures.
use super::{STEEL, STONE, Site, V, YELLOW, area};
use crate::level::building::{
    details::{Finish, TIN},
    solid,
};

const PIPES: &str = "warehouse_pipe_metal01";
const GREEN: &str = "ship_container_01_green";
const RED: &str = "ship_container_01_red";

fn container(f: &mut Finish, [x, y, z]: V, material: &'static str) {
    let m = f.mesh(material);
    let k = m.positions.len();
    solid(m, [x - 3., y, z - 1.2], [x + 3., y + 2.55, z + 1.2], 0.);
    for (i, p) in m.positions.iter().enumerate().skip(k) {
        let n = m.normals.as_ref().unwrap()[i];
        let u = (p[0] - x) / 6. + 0.5;
        let v = 1. - (p[1] - y) / 2.55;
        let w = (p[2] - z) / 2.4 + 0.5;
        m.uv0.as_mut().unwrap()[i] = if n[0].abs() > 0.5 {
            [
                0.002 + if n[0] > 0. { 1. - w } else { w } * 0.49,
                0.51 + v * 0.485,
            ]
        } else {
            [
                0.002 + u * 0.996,
                0.01 + (if n[1].abs() > 0.5 { w } else { v }) * 0.42,
            ]
        };
    }
    for dx in [-3., 3.] {
        for dz in [-1.2, 1.2] {
            f.bar(
                STEEL,
                [x + dx - 0.045, y, z + dz - 0.045],
                [x + dx + 0.045, y + 2.55, z + dz + 0.045],
            );
        }
    }
}

impl Site {
    pub(super) fn cargo(&mut self, [x, y, z]: V, variant: usize) {
        let pair = variant.is_multiple_of(3);
        if variant.is_multiple_of(4) {
            let at = [x - 3.55, y, z + 2.67];
            self.lamp(at);
            self.collider(
                [at[0] - 0.13, y, at[2] - 0.13],
                [at[0] + 0.13, y + 1.07, at[2] + 0.13],
            );
            self.occupied.push(area(at, [0.2; 2]));
        }
        let rows = if pair { 2 } else { 1 };
        for r in 0..rows {
            let at = if pair { z + (r as f32 - 0.5) * 2.65 } else { z };
            let count = 1 + (variant + r) % 2;
            for k in 0..count {
                let colour = if (variant + r + k) & 1 == 0 {
                    GREEN
                } else {
                    RED
                };
                container(&mut self.structures, [x, y + k as f32 * 2.55, at], colour);
            }
            self.collider(
                [x - 3., y, at - 1.2],
                [x + 3., y + count as f32 * 2.55, at + 1.2],
            );
            self.occupied.push(area([x, y, at], [3., 1.24]));
        }
    }

    pub(super) fn furnace(&mut self, [x, y, z]: V) {
        let f = &mut self.structures;
        f.bar(STONE, [x - 4.4, y, z - 3.1], [x + 4.4, y + 0.7, z + 3.1]);
        for i in [-1., 1.] {
            let a = x + 2.18 * i;
            f.post(TIN, [a, y + 0.7, z], 7.9, [2.; 2], 12);
            for h in [1.1, 4.2, 8.35] {
                f.post(STEEL, [a, y + h, z], 0.2, [2.08; 2], 12);
            }
            f.post(STEEL, [a, y + 8.6, z], 1.9, [2., 1.17], 12);
            let brick = "filler_117_v1_brick_01";
            f.post(brick, [a, y + 10.5, z], 9., [1.13, 0.98], 10);
            for j in 0..5 {
                let r = 0.98 - j as f32 * 0.04;
                f.post(
                    if j % 2 == 0 {
                        "airport_white_concrete"
                    } else {
                        brick
                    },
                    [a, y + 19.5 + j as f32 * 1.25, z],
                    1.25,
                    [r, r - 0.04],
                    10,
                );
            }
            f.post(STEEL, [a, y + 25.75, z], 0.46, [0.95; 2], 10);
            for dx in [-0.38, 0., 0.38] {
                f.post(PIPES, [a + dx, y + 0.7, z - 2.27], 6., [0.145; 2], 6);
            }
        }
        f.bar(
            STEEL,
            [x - 3.7, y + 6.6, z - 2.46],
            [x + 3.7, y + 6.95, z - 1.83],
        );
        self.collider([x - 4.4, y, z - 3.1], [x + 4.4, y + 0.7, z + 3.1]);
        self.collider([x - 4.18, y + 0.7, z - 2.3], [x + 4.18, y + 8.5, z + 2.]);
        self.occupied.push(area([x, y, z], [4.4, 3.1]));
    }

    pub(super) fn crane(&mut self, [x, y, z]: V) {
        let f = &mut self.structures;
        f.bar(STONE, [x - 3.7, y, z - 2.9], [x + 3.7, y + 0.5, z + 2.9]);
        for side in [-1., 1.] {
            for dx in [-3., 3.] {
                f.bar(
                    STEEL,
                    [x + dx - 0.27, y + 0.5, z + side * 2. - 0.27],
                    [x + dx + 0.27, y + 9.7, z + side * 2. + 0.27],
                );
            }
            let v = z + side * 2.;
            for k in 0..3 {
                let h = y + 0.6 + 3. * k as f32;
                for rise in [-3., 3.] {
                    let bottom = h + 1.5 - rise * 0.5;
                    solid(
                        f.mesh(YELLOW),
                        [x - 3., bottom, v - 0.11],
                        [x + 3., bottom + 0.25, v + 0.11],
                        rise,
                    );
                }
            }
        }
        f.bar(
            YELLOW,
            [x - 4.6, y + 9.6, z - 2.62],
            [x + 3.8, y + 10.5, z + 2.62],
        );
        f.bar(
            TIN,
            [x - 4.1, y + 10.5, z - 2.2],
            [x - 0.6, y + 12.9, z + 2.2],
        );
        // Operator cab at the pivot, counterweight and tapered steel jib.
        f.bar(
            YELLOW,
            [x + 1.1, y + 10.5, z - 2.2],
            [x + 3.4, y + 11.45, z + 2.2],
        );
        f.bar(
            STEEL,
            [x + 1.2, y + 11.45, z - 2.1],
            [x + 3.3, y + 12.9, z + 2.1],
        );
        f.bar(
            YELLOW,
            [x + 1., y + 12.9, z - 2.3],
            [x + 3.65, y + 13.22, z + 2.3],
        );
        f.bar(
            STONE,
            [x - 5.8, y + 10.5, z - 2.],
            [x - 4.1, y + 12., z + 2.],
        );
        for side in [-1., 1.] {
            let v = z + side * 1.1;
            for h in [0., 1.46] {
                solid(
                    f.mesh(YELLOW),
                    [x - 1., y + 13. + h, v - 0.13],
                    [x + 10., y + 13.28 + h, v + 0.13],
                    7.,
                );
            }
            for i in 0..8 {
                let a = x - 1. + i as f32 * 1.375;
                let rise = if i % 2 == 0 { 1.46 } else { -1.46 };
                let h = y + 13.1 + i as f32 * 0.875 + 0.73 - rise * 0.5;
                solid(
                    f.mesh(STEEL),
                    [a, h, v - 0.085],
                    [a + 1.375, h + 0.15, v + 0.085],
                    0.875 + rise,
                );
            }
            solid(
                f.mesh(STEEL),
                [x - 4., y + 12.85, v - 0.12],
                [x - 1.68, y + 13.08, v + 0.12],
                6.65,
            );
            solid(
                f.mesh(STEEL),
                [x - 1.68, y + 19.5, v - 0.13],
                [x + 1., y + 19.72, v + 0.13],
                -3.85,
            );
            solid(
                f.mesh(STEEL),
                [x - 1.68, y + 19.47, v - 0.04],
                [x + 10., y + 19.55, v + 0.04],
                2.08,
            );
            f.post(STEEL, [x + 9.7, y + 12., v], 8.3, [0.038; 2], 4);
        }
        f.bar(
            YELLOW,
            [x + 9.3, y + 20.1, z - 1.3],
            [x + 10.15, y + 20.63, z + 1.3],
        );
        f.bar(
            STEEL,
            [x + 9.3, y + 11.74, z - 1.3],
            [x + 10.1, y + 12.21, z + 1.3],
        );
        f.post(YELLOW, [x + 9.7, y + 10.86, z], 0.88, [0.36, 0.13], 8);
        self.collider([x - 3.7, y, z - 2.9], [x + 3.7, y + 0.5, z + 2.9]);
        for dx in [-3., 3.] {
            self.collider(
                [x + dx - 0.27, y + 0.5, z - 2.27],
                [x + dx + 0.27, y + 9.7, z + 2.27],
            );
        }
        for dz in [-2., 2.] {
            self.collider(
                [x - 3., y + 0.5, z + dz - 0.15],
                [x + 3., y + 9.7, z + dz + 0.15],
            );
        }
        self.occupied.push(area([x, y, z], [3.7, 2.9]));
    }
}
