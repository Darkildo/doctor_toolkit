//! Single-stroke enamel lettering on the cornice. Glyphs are authored on
//! a 4 × 6 grid, with packed (column, row) decimal digits and the
//! bottom-left corner as origin. A space separates independent strokes.
use super::{
    Building, V,
    details::{Finish, STEEL},
};
use crate::resource::mesh_build::PartGeometry;
use crate::scene::Scene;

pub(in crate::level) fn allowed(text: &str) -> bool {
    text.len() <= 24
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" -.'".contains(&c))
}

fn glyph(c: u8) -> &'static [&'static [u8]] {
    match c.to_ascii_uppercase() {
        b'A' => &[&[0, 26, 40], &[12, 32]],
        b'B' => &[&[0, 6, 36, 45, 44, 33, 42, 41, 30, 0], &[3, 33]],
        b'C' => &[&[45, 36, 16, 5, 1, 10, 30, 41]],
        b'D' => &[&[0, 6, 36, 45, 41, 30, 0]],
        b'E' => &[&[46, 6, 0, 40], &[3, 33]],
        b'F' => &[&[46, 6, 0], &[3, 33]],
        b'G' => &[&[45, 36, 16, 5, 1, 10, 30, 41, 43, 23]],
        b'H' => &[&[0, 6], &[40, 46], &[3, 43]],
        b'I' => &[&[6, 46], &[26, 20], &[0, 40]],
        b'J' => &[&[6, 46, 41, 30, 10, 1, 2]],
        b'K' => &[&[6, 0], &[46, 2], &[13, 40]],
        b'L' => &[&[6, 0, 40]],
        b'M' => &[&[0, 6, 23, 46, 40]],
        b'N' => &[&[0, 6, 40, 46]],
        b'O' | b'0' => &[&[10, 1, 5, 16, 36, 45, 41, 30, 10]],
        b'P' => &[&[0, 6, 36, 45, 44, 33, 3]],
        b'Q' => &[&[10, 1, 5, 16, 36, 45, 41, 30, 10], &[22, 40]],
        b'R' => &[&[0, 6, 36, 45, 44, 33, 3], &[13, 40]],
        b'S' => &[&[45, 36, 16, 5, 4, 13, 33, 42, 41, 30, 10, 1]],
        b'T' => &[&[6, 46], &[26, 20]],
        b'U' => &[&[6, 1, 10, 30, 41, 46]],
        b'V' => &[&[6, 20, 46]],
        b'W' => &[&[6, 10, 23, 30, 46]],
        b'X' => &[&[6, 40], &[0, 46]],
        b'Y' => &[&[6, 23, 46], &[23, 20]],
        b'Z' => &[&[6, 46, 0, 40]],
        b'1' => &[&[4, 26, 20], &[0, 40]],
        b'2' => &[&[5, 16, 36, 45, 44, 0, 40]],
        b'3' => &[&[6, 46, 23, 33, 42, 41, 30, 0]],
        b'4' => &[&[30, 36, 2, 42]],
        b'5' => &[&[46, 6, 3, 33, 42, 41, 30, 0]],
        b'6' => &[&[36, 16, 5, 1, 10, 30, 41, 42, 33, 3]],
        b'7' => &[&[6, 46, 10]],
        b'8' => &[
            &[10, 1, 2, 13, 4, 5, 16, 36, 45, 44, 33, 42, 41, 30, 10],
            &[13, 33],
        ],
        b'9' => &[&[43, 13, 4, 5, 16, 36, 45, 41, 30, 10]],
        b'-' => &[&[3, 43]],
        b'.' => &[&[20, 21]],
        39 => &[&[26, 24]],
        _ => &[],
    }
}

pub(in crate::level) fn letter(mesh: &mut PartGeometry, c: u8, [x, y, z]: V, scale: f32) {
    for line in glyph(c) {
        for pair in line.windows(2) {
            let at = |value: u8| {
                [
                    x - f32::from(value / 10) * scale,
                    y + f32::from(value % 10) * scale,
                ]
            };
            let [a, b] = at(pair[0]);
            let [u, v] = at(pair[1]);
            let r = 0.43 * scale / (a - u).hypot(b - v);
            let d = (u - a) * r;
            let h = (v - b) * r;
            let start = mesh.positions.len() as u32;
            for (p, q) in [
                (a - d + h, b - h - d),
                (a - d - h, b - h + d),
                (u + d - h, v + h + d),
                (u + d + h, v + h - d),
            ] {
                mesh.positions.push([p, q, z]);
                mesh.normals.get_or_insert_default().push([0., 0., -1.]);
                mesh.uv0.get_or_insert_default().push([p, -q]);
            }
            mesh.triangles
                .extend([[start, start + 1, start + 2], [start, start + 2, start + 3]]);
        }
    }
}

impl Building {
    pub(super) fn sign(&self, scene: &mut Scene) {
        let text = self.sign.trim();
        if text.is_empty() {
            return;
        }
        let units = (6 * text.len() - 2) as f32;
        let s = 0.079_f32.min((self.width - 1.5) / units);
        let half = units * s * 0.5;
        let y = self.height + 0.38;
        let z = -self.depth * 0.5;
        let face = z - if self.storeys == 1 { 0.72 } else { 0.29 };
        let mut f = Finish::default();
        let rim = "LuciousEntVenue_yellowmark";
        f.bar(
            STEEL,
            [-half - 0.44, y - 0.4, face],
            [half + 0.44, y + 0.4, z],
        );
        for dy in [-0.366, 0.323] {
            f.bar(
                rim,
                [-half - 0.39, y + dy, face - 0.016],
                [half + 0.39, y + dy + 0.043, face],
            );
        }
        let paint = "Lit_sign_static_01_white_bright";
        for (i, c) in text.bytes().enumerate() {
            letter(
                f.mesh(paint),
                c,
                [half - 6. * i as f32 * s, y - 3. * s, face - 0.018],
                s,
            );
        }
        f.push(scene, "sign");
    }
}

#[test]
fn the_entire_alphabet_faces_the_street() {
    assert!(!allowed("АБВ"));
    assert!(!allowed(&"A".repeat(25)));
    assert!(allowed("Blue Cup Coffee"));
    for c in b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-.'" {
        let mut m = PartGeometry::default();
        letter(&mut m, *c, [0.; 3], 1.);
        assert!(!m.triangles.is_empty());
        for tri in m.triangles {
            let [a, b, c] = tri.map(|k| m.positions[k as usize]);
            assert!((b[0] - a[0]) * (c[1] - a[1]) < (b[1] - a[1]) * (c[0] - a[0]));
        }
    }
}
