//! Low-polygon furnishings in building-local metres. They share house
//! materials and collision, without spawning scripts or dynamic objects.
use super::{Item, Kind};
use crate::level::building::details::{Finish, STEEL, TIN, WOOD};

const CLOTH: &str = "airport_white_concrete";
const HARDWOOD: &str = "diner_counterwood01_red";
const BRASS: &str = "LuciousEntVenue_yellowmark";
const PANEL: &str = "diner_counterwood01_red";
const WINDOW: &str = "airport_white_concrete";
const BLUE: &str = "room_073_art_07_deco_blue";

impl Item {
    pub(super) fn fixture(&self, f: &mut Finish, y: f32) {
        use Kind::*;
        let (x, z) = (self.x, self.z);
        let [w, d] = self.radius();
        // Keep the entire fixture within the box used by the planner.
        let bar =
            |f: &mut Finish, mat: &'static str, a: f32, h: f32, b: f32, c: f32, k: f32, e: f32| {
                f.bar(mat, [x + a, y + h, z + b], [x + c, y + k, z + e])
            };
        match self.kind {
            Teller | Display | FishTray => {
                bar(
                    f,
                    HARDWOOD,
                    -w + 0.07,
                    0.,
                    -d + 0.07,
                    w - 0.07,
                    0.93,
                    d - 0.07,
                );
                bar(
                    f,
                    if self.kind == FishTray { STEEL } else { WOOD },
                    -w,
                    0.91,
                    -d,
                    w,
                    1.02,
                    d,
                );
                for i in [-w + 0.08, w - 0.15] {
                    bar(f, BRASS, i, 0.05, -d + 0.038, i + 0.07, 0.91, -d + 0.07);
                }
                if self.kind == Teller {
                    for i in 0..=10 {
                        let a = (w - 0.1) * (i as f32 / 5. - 1.);
                        bar(f, STEEL, a - 0.018, 1.29, -0.06, a + 0.018, 2.14, -0.02);
                    }
                    bar(f, BRASS, -w, 1.26, -0.1, w, 1.33, 0.);
                    bar(f, BRASS, -w, 2.12, -0.1, w, 2.27, 0.);
                    for a in [-w, w - 0.08] {
                        bar(f, WOOD, a, 1., -0.1, a + 0.08, 2.28, 0.);
                    }
                } else {
                    let ice = self.kind == FishTray;
                    bar(
                        f,
                        if ice { WINDOW } else { STEEL },
                        -w + 0.06,
                        1.02,
                        -d + 0.08,
                        w - 0.06,
                        1.08,
                        d - 0.08,
                    );
                    for i in 0..5 {
                        let a = (w - 0.23) * (i as f32 / 2. - 1.);
                        if ice {
                            bar(f, STEEL, a - 0.086, 1.08, -0.25, a + 0.086, 1.16, 0.19);
                            bar(f, WOOD, a - 0.14, 1.09, 0.19, a + 0.14, 1.14, 0.3);
                        } else {
                            bar(f, BLUE, a - 0.15, 1.08, -0.14, a + 0.15, 1.15, 0.14);
                            f.post(BRASS, [x + a, y + 1.15, z], 0.07, [0.054, 0.095], 6);
                        }
                    }
                    bar(f, STEEL, -w + 0.05, 1., d - 0.12, w - 0.05, 1.34, d - 0.04);
                }
            }
            Pallet => {
                for a in [-w, 0., w - 0.15] {
                    bar(f, WOOD, a, 0., -d, a + 0.15, 0.14, d);
                }
                for a in [-w, 0.] {
                    for h in [0.14, 1.] {
                        bar(
                            f,
                            HARDWOOD,
                            a + 0.015,
                            h,
                            -d + 0.03,
                            a + w - 0.015,
                            h + 0.85,
                            d - 0.03,
                        );
                        for b in [a + 0.13, a + w - 0.19] {
                            bar(f, STEEL, b, h, -d + 0.02, b + 0.06, h + 0.86, d - 0.02);
                        }
                    }
                }
            }
            Casks => {
                for a in [-0.46, 0.46] {
                    f.post(HARDWOOD, [x + a, y, z], 1.22, [0.43; 2], 10);
                    for h in [0.06, 0.57, 1.11] {
                        f.post(STEEL, [x + a, y + h, z], 0.07, [0.45; 2], 10);
                    }
                }
            }
            Press => {
                bar(f, STEEL, -w, 0., -d, w, 0.75, d);
                for a in [-w, w - 0.18] {
                    bar(f, TIN, a, 0.75, -0.22, a + 0.18, 2.35, 0.22);
                }
                bar(f, STEEL, -w, 2.27, -d, w, 2.54, d);
                f.post(BRASS, [x, y + 1.24, z], 1.04, [0.2; 2], 8);
                bar(f, STEEL, -0.58, 1.18, -0.4, 0.58, 1.32, 0.4);
            }
            Locker => {
                bar(f, STEEL, -w, 0., -d + 0.08, w, 2.17, d);
                for i in 0..3 {
                    let a = -w + 2. * w * i as f32 / 3.;
                    bar(
                        f,
                        "vault_door_metal_01_frame",
                        a + 0.03,
                        0.05,
                        -d + 0.041,
                        a + 2. * w / 3. - 0.03,
                        2.12,
                        -d + 0.08,
                    );
                    bar(f, BRASS, a + 0.13, 0.98, -d, a + 0.18, 1.09, -d + 0.041);
                }
            }
            Dining => {
                f.post(STEEL, [x, y, z], 0.74, [0.22, 0.07], 8);
                f.post(WOOD, [x, y + 0.74, z], 0.09, [0.66; 2], 12);
                for a in [-0.94, 0.94] {
                    f.post(STEEL, [x + a, y, z], 0.4, [0.14; 2], 6);
                    f.post(PANEL, [x + a, y + 0.4, z], 0.11, [0.27; 2], 8);
                }
                for a in [-0.39, 0.39] {
                    f.post(WINDOW, [x + a, y + 0.83, z], 0.13, [0.07, 0.09], 8);
                }
            }
            Billiards => {
                for a in [-w + 0.25, w - 0.25] {
                    for b in [-d + 0.19, d - 0.19] {
                        f.post(WOOD, [x + a, y, z + b], 0.64, [0.09, 0.13], 6);
                    }
                }
                bar(f, WOOD, -w, 0.64, -d, w, 0.84, d);
                bar(
                    f,
                    BLUE,
                    -w + 0.12,
                    0.84,
                    -d + 0.12,
                    w - 0.12,
                    0.852,
                    d - 0.12,
                );
                for a in [-w, w - 0.12] {
                    bar(f, HARDWOOD, a, 0.84, -d, a + 0.12, 0.93, d);
                }
                for b in [-d, d - 0.12] {
                    bar(f, HARDWOOD, -w + 0.12, 0.84, b, w - 0.12, 0.93, b + 0.12);
                }
                for (a, b, mat) in [
                    (-0.88, 0., WINDOW),
                    (0.52, 0., BRASS),
                    (0.67, 0.095, STEEL),
                    (0.67, -0.095, PANEL),
                ] {
                    f.post(mat, [x + a, y + 0.85, z + b], 0.096, [0.05; 2], 6);
                }
            }
            Sofa => {
                bar(f, WOOD, -w, 0., -d, w, 0.24, d);
                for a in [-w, w - 0.17] {
                    bar(f, PANEL, a, 0.24, -d, a + 0.17, 0.73, d);
                }
                bar(f, PANEL, -w + 0.17, 0.24, d - 0.21, w - 0.17, 1.08, d);
                for a in [-w + 0.18, 0.01] {
                    bar(f, CLOTH, a, 0.24, -d, w - 0.19 + a, 0.48, d - 0.21);
                }
            }
            Bed => {
                bar(f, HARDWOOD, -w, 0., -d, w, 0.29, d);
                bar(f, WOOD, -w, 0.29, d - 0.09, w, 1.06, d);
                bar(
                    f,
                    CLOTH,
                    -w + 0.02,
                    0.29,
                    -d + 0.02,
                    w - 0.02,
                    0.57,
                    d - 0.1,
                );
                bar(f, PANEL, -w, 0.57, -d, w, 0.61, 0.16);
                for a in [-w + 0.1, 0.05] {
                    bar(f, WINDOW, a, 0.57, 0.43, a + w - 0.16, 0.72, d - 0.19);
                }
            }
            Desk | Bench | Shelf | Light | Cover => unreachable!(),
        }
    }
}

#[test]
fn brooklyn_landmarks_keep_the_aisle_clear_and_contain_their_furniture() {
    use crate::level::city::Project;
    use std::collections::BTreeSet;

    let project = Project::brooklyn().unwrap();
    let mut names = BTreeSet::new();
    for block in &project.blocks {
        for lot in &block.pins {
            let b = &lot.building;
            assert!(b.valid(), "{} {}", block.id, lot.id);
            assert!(!b.sign.is_empty() && names.insert(&b.sign));
            assert!(!b.furnishing.items.is_empty());
            for item in &b.furnishing.items {
                if item.kind == Kind::Light {
                    continue;
                }
                let [w, d] = item.radius();
                assert!(item.x.abs() - w >= 1.8, "{} {item:?}", b.sign);
                if matches!(
                    item.kind,
                    Kind::Desk | Kind::Bench | Kind::Shelf | Kind::Cover
                ) {
                    continue;
                }
                let mut f = Finish::default();
                item.fixture(&mut f, 0.);
                assert!(!f.0.is_empty());
                for (_, geometry) in f.0 {
                    for [x, y, z] in geometry.positions {
                        assert!(
                            (x - item.x).abs() <= w + 0.001
                                && (z - item.z).abs() <= d + 0.001
                                && (0.0..b.height - 0.22).contains(&y),
                            "{item:?} ({x},{y},{z})"
                        );
                    }
                }
            }
        }
    }
    assert!(names.len() >= 14);
    let p = project.preview().unwrap();
    assert!(p.conflicts.is_empty(), "{:?}", p.conflicts);
}
