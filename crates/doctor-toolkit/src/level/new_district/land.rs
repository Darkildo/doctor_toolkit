//! The land of a new district as triangles: shaped pieces with walls going
//! down, or a model of a file; roads laid over it; the height at a point.

use crate::resource::mesh_build::PartGeometry;
use crate::scene::{Scene, SceneMaterial, ScenePart};
use crate::{Error, Result};

use super::{Piece, Street, Surface};

/// Side of the squares a flat piece is cut into, metres: light is worked
/// out per vertex and the collision stays fine enough for the wheels.
const SQUARE: f32 = 10.0;
/// Longest stretch of a road between two rows of its vertices.
pub(super) const STRETCH: f32 = 4.0;
/// How far a road lies above the ground, and one road above another where
/// they cross: two faces at one height flicker.
const ABOVE: f32 = 0.03;
const NEXT_ABOVE: f32 = 0.01;
pub(super) fn road_lift(index: usize) -> f32 {
    ABOVE + NEXT_ABOVE * (index % 8) as f32
}

/// Metres a picture of a surface covers.
const PICTURE: f32 = 6.0;
/// Vertices of one draw record (its indices are 16 bits wide).
const MOST_VERTICES: usize = 60_000;

fn bad(what: impl Into<String>) -> Error {
    Error::InvalidArgument(what.into())
}

/// Triangles of one surface.
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uv: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
}

/// Into how many squares a piece is cut along the axis `k`.
fn squares(p: &Piece, k: usize) -> usize {
    let step = if p.slope.is_some_and(|s| s.axis() == k) {
        2.
    } else {
        SQUARE
    };
    ((p.max[k] - p.min[k]) / step).ceil().max(1.) as usize
}

/// Vertices of [`Sheet::piece`].
fn vertices(p: &Piece) -> usize {
    let (nx, nz) = (squares(p, 0), squares(p, 1));
    let long = p.slope.map_or(1, |s| squares(p, s.axis()));
    (nx + 1) * (nz + 1) + 4 * (2 * long + 2)
}

fn too_large(vertices: usize) -> Error {
    bad(format!(
        "the land has {vertices} vertices in one surface, at most {MOST_VERTICES} fit: split it \
         into two districts"
    ))
}

/// Refuses pieces [`Land::scene`] would refuse, before anything is built.
pub(super) fn check_size(pieces: &[Piece]) -> Result<()> {
    for (n, p) in pieces.iter().enumerate() {
        if pieces[..n].iter().any(|o| o.surface == p.surface) {
            continue;
        }
        let total = pieces[n..]
            .iter()
            .filter(|o| o.surface == p.surface)
            .map(vertices)
            .fold(0, usize::saturating_add);
        if total > MOST_VERTICES {
            return Err(too_large(total));
        }
    }
    Ok(())
}

impl Sheet {
    fn vertex(&mut self, p: [f32; 3], n: [f32; 3], uv: [f32; 2]) -> u32 {
        self.positions.push(p);
        self.normals.push(n);
        self.uv.push(uv);
        self.positions.len() as u32 - 1
    }

    /// The top of a piece in squares, and its four walls.
    fn piece(&mut self, p: &Piece) {
        let ([x0, z0], [x1, z1]) = (p.min, p.max);
        let count = |k: usize| squares(p, k);
        let (nx, nz) = (count(0), count(1));
        let base = self.positions.len() as u32;
        for i in 0..=nx {
            for k in 0..=nz {
                let x = x0 + (x1 - x0) * i as f32 / nx as f32;
                let z = z0 + (z1 - z0) * k as f32 / nz as f32;
                let (y, normal) = p.surface_at([x, z]);
                self.vertex([x, y, z], normal, [x / PICTURE, z / PICTURE]);
            }
        }
        let row = nz as u32 + 1;
        for i in 0..nx as u32 {
            for k in 0..nz as u32 {
                let a = base + i * row + k;
                let b = a + row;
                self.triangles.push([a, a + 1, b + 1]);
                self.triangles.push([a, b + 1, b]);
            }
        }
        let bottom = p.bottom();
        for (a, b, n) in [
            ([x0, z1], [x1, z1], [0.0, 0.0, 1.0]),
            ([x1, z0], [x0, z0], [0.0, 0.0, -1.0]),
            ([x1, z1], [x1, z0], [1.0, 0.0, 0.0]),
            ([x0, z0], [x0, z1], [-1.0, 0.0, 0.0]),
        ] {
            let long = (b[0] - a[0]).abs() + (b[1] - a[1]).abs();
            // Match the top's subdivisions on both long sides. A single
            // wall would stick out above the dipped half of a ramp.
            let parts = match p.slope {
                Some(s) if a[s.axis()] != b[s.axis()] => count(s.axis()),
                _ => 1,
            };
            for i in 0..parts {
                let edge = |i: usize| {
                    let t = i as f32 / parts as f32;
                    let point = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
                    let (y, _) = p.surface_at(point);
                    ([point[0], y, point[1]], long * t / PICTURE)
                };
                let (a, u) = edge(i);
                let (b, v) = edge(i + 1);
                let k = self.vertex([a[0], bottom, a[2]], n, [u, (a[1] - bottom) / PICTURE]);
                self.vertex([b[0], bottom, b[2]], n, [v, (b[1] - bottom) / PICTURE]);
                self.vertex(b, n, [v, 0.]);
                self.vertex(a, n, [u, 0.]);
                self.triangles.push([k, k + 1, k + 2]);
                self.triangles.push([k, k + 2, k + 3]);
            }
        }
    }
}

/// The land: its sheets by surface; roads are drawn and stood on as well.
#[derive(Debug, Clone, Default)]
pub struct Land {
    pub sheets: Vec<(Surface, Sheet)>,
    /// How many of the sheets are the ground without the roads.
    ground: usize,
    pub(super) has_slopes: bool,
}

/// Height of the triangle `t` over the point, when it is under it.
fn height_in(t: [[f32; 3]; 3], x: f32, z: f32) -> Option<f32> {
    let [a, b, c] = t;
    let d = (b[2] - c[2]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[2] - c[2]);
    if d.abs() < 1e-6 {
        return None; // a wall
    }
    let u = ((b[2] - c[2]) * (x - c[0]) + (c[0] - b[0]) * (z - c[2])) / d;
    let v = ((c[2] - a[2]) * (x - c[0]) + (a[0] - c[0]) * (z - c[2])) / d;
    let w = 1.0 - u - v;
    (u >= -1e-4 && v >= -1e-4 && w >= -1e-4).then(|| u * a[1] + v * b[1] + w * c[1])
}

impl Land {
    /// The flat pieces of a plan.
    pub fn flat(pieces: &[Piece]) -> Self {
        let mut land = Self::default();
        for p in pieces {
            land.sheet(p.surface).piece(p);
        }
        land.ground = land.sheets.len();
        land.has_slopes = pieces.iter().any(|p| p.slope.is_some());
        land
    }

    /// The parts of a model file at `position`; every part has `surface`
    /// (the materials of the file have their own names, see `create`).
    pub fn model(scene: &Scene, position: [f32; 3], surface: Surface) -> Result<Self> {
        let mut sheet = Sheet::default();
        for part in &scene.parts {
            let g = &part.geometry;
            let base = sheet.positions.len() as u32;
            sheet.positions.extend(
                g.positions
                    .iter()
                    .map(|p| std::array::from_fn::<f32, 3, _>(|k| p[k] + position[k])),
            );
            let flat = vec![[0.0, 1.0, 0.0]; g.positions.len()];
            sheet
                .normals
                .extend(g.normals.as_ref().unwrap_or(&flat).iter());
            match &g.uv0 {
                Some(uv) => sheet.uv.extend(uv.iter()),
                None => sheet
                    .uv
                    .extend(g.positions.iter().map(|p| [p[0] / PICTURE, p[2] / PICTURE])),
            }
            sheet
                .triangles
                .extend(g.triangles.iter().map(|t| t.map(|v| v + base)));
        }
        if sheet.triangles.is_empty() {
            return Err(bad("the model of the land has no triangles"));
        }
        Ok(Self {
            sheets: vec![(surface, sheet)],
            ground: 1,
            has_slopes: false,
        })
    }

    fn sheet(&mut self, surface: Surface) -> &mut Sheet {
        let k = match self.sheets.iter().position(|(s, _)| *s == surface) {
            Some(k) => k,
            None => {
                self.sheets.push((surface, Sheet::default()));
                self.sheets.len() - 1
            }
        };
        &mut self.sheets[k].1
    }

    /// Height of the ground (without the roads) at a point; none outside.
    /// Of several, the highest.
    pub fn height(&self, x: f32, z: f32) -> Option<f32> {
        self.sheets[..self.ground]
            .iter()
            .flat_map(|(_, s)| {
                s.triangles
                    .iter()
                    .map(move |t| t.map(|v| s.positions[v as usize]))
            })
            .filter_map(|t| height_in(t, x, z))
            .max_by(f32::total_cmp)
    }

    /// A valid slope on each piece does not guarantee a continuous joint:
    /// two independent pieces may disagree on the height of their seam.
    fn check_approach(&self, road: usize, line: &[[f32; 2]]) -> Result<()> {
        let mut previous = None;
        for here in resample(line, false, 1.) {
            crate::work::check()?;
            let [x, z] = here;
            let y = self.height(x, z).ok_or_else(|| {
                bad(format!(
                    "road {road} crosses a gap at X {x:.1}, Z {z:.1}: extend the approach"
                ))
            })?;
            if let Some((point, height)) = previous {
                let step: f32 = y - height;
                if step.abs() > super::MAX_GRADE * far(point, here) + 0.01 {
                    return Err(bad(format!(
                        "road {road} has a height step of {step:.2} m at X {x:.1}, Z {z:.1}: match the heights of adjoining pieces"
                    )));
                }
            }
            previous = Some((here, y));
        }
        Ok(())
    }

    /// Lays the roads over the ground. A road that leaves it is refused.
    pub fn pave(&mut self, streets: &[Street]) -> Result<()> {
        let mut road = Sheet::default();
        for (r, street) in streets.iter().enumerate() {
            // Refuse an oversized segment before allocating its subdivisions.
            let rows = street
                .stretches()
                .map(|(a, b)| (far(a, b) / STRETCH).ceil().max(1.))
                .sum::<f32>();
            if !rows.is_finite()
                || rows > (MOST_VERTICES.saturating_sub(road.positions.len()) / 2) as f32
            {
                return Err(bad(format!(
                    "road {r} exceeds the road surface vertex budget"
                )));
            }
            let line = resample(&street.points, street.closed, STRETCH);
            let up = road_lift(r);
            let half = street.width() / 2.0;
            let sides = [
                offset(&line, street.closed, -half),
                offset(&line, street.closed, half),
            ];
            if self.has_slopes {
                for trace in [&line, &sides[0], &sides[1]] {
                    self.check_approach(r, trace)?;
                }
            }
            let base = road.positions.len() as u32;
            let mut along = 0.0;
            for (i, p) in line.iter().enumerate() {
                if i > 0 {
                    along += far(line[i - 1], *p);
                }
                for (side, u) in sides.iter().zip([0.0, 1.0]) {
                    let [x, z] = side[i];
                    let y = self.height(x, z).ok_or_else(|| {
                        bad(format!(
                            "road {r} leaves the land at {x:.1}, {z:.1}: keep it at least \
                             {half:.1} m (half its width) from the edge"
                        ))
                    })?;
                    road.vertex([x, y + up, z], [0.0, 1.0, 0.0], [u, along / street.width()]);
                }
            }
            for i in 0..line.len() as u32 - 1 {
                let a = base + 2 * i;
                road.triangles.push([a, a + 1, a + 3]);
                road.triangles.push([a, a + 3, a + 2]);
            }
        }
        // Faces up whatever way the road goes.
        for t in &mut road.triangles {
            let [a, b, c] = t.map(|v| road.positions[v as usize]);
            let up = (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]);
            if up < 0.0 {
                t.swap(1, 2);
            }
        }
        if !road.triangles.is_empty() {
            self.sheets.push((Surface::Road, road));
        }
        Ok(())
    }

    /// Lowest and highest corner.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut b = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in self.sheets.iter().flat_map(|(_, s)| &s.positions) {
            for (k, &v) in p.iter().enumerate() {
                b.0[k] = b.0[k].min(v);
                b.1[k] = b.1[k].max(v);
            }
        }
        b
    }

    pub fn triangles(&self) -> usize {
        self.sheets.iter().map(|(_, s)| s.triangles.len()).sum()
    }

    /// As a model for the importer, about `origin`; the materials have the
    /// names `material` gives.
    pub fn scene(
        &self,
        name: &str,
        origin: [f32; 3],
        material: impl Fn(Surface) -> String,
    ) -> Result<Scene> {
        let mut scene = Scene {
            name: name.to_owned(),
            ..Default::default()
        };
        for (n, (surface, s)) in self.sheets.iter().enumerate() {
            if s.positions.len() > MOST_VERTICES {
                return Err(too_large(s.positions.len()));
            }
            let part = format!("{name}_{n}");
            scene.materials.push(SceneMaterial {
                name: material(*surface),
                ..Default::default()
            });
            scene.parts.push(ScenePart {
                name: part.clone(),
                object: part.clone(),
                material: Some(n),
                geometry: PartGeometry {
                    name: part,
                    positions: s
                        .positions
                        .iter()
                        .map(|p| std::array::from_fn(|k| p[k] - origin[k]))
                        .collect(),
                    normals: Some(s.normals.clone()),
                    uv0: Some(s.uv.clone()),
                    triangles: s.triangles.clone(),
                    ..Default::default()
                },
            });
        }
        Ok(scene)
    }
}

pub fn far(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// The line with points at most `step` apart; a closed one ends where it
/// began.
pub fn resample(points: &[[f32; 2]], closed: bool, step: f32) -> Vec<[f32; 2]> {
    let mut line: Vec<[f32; 2]> = points.to_vec();
    if closed && let Some(&first) = line.first() {
        line.push(first);
    }
    let mut out = Vec::new();
    for pair in line.windows(2) {
        let n = (far(pair[0], pair[1]) / step).ceil().max(1.0) as usize;
        for i in 0..n {
            let t = i as f32 / n as f32;
            out.push(std::array::from_fn(|k| {
                pair[0][k] + (pair[1][k] - pair[0][k]) * t
            }));
        }
    }
    out.extend(line.last());
    out
}

/// The line moved aside by `by` metres, corner against corner. A closed one
/// repeats its first point at the end, as `line` does.
pub fn offset(line: &[[f32; 2]], closed: bool, by: f32) -> Vec<[f32; 2]> {
    let n = line.len();
    let dir = |a: [f32; 2], b: [f32; 2]| {
        let l = far(a, b).max(1e-6);
        [(b[0] - a[0]) / l, (b[1] - a[1]) / l]
    };
    (0..n)
        .map(|i| {
            let before = match i {
                0 if closed => Some(dir(line[n - 2], line[0])),
                0 => None,
                _ => Some(dir(line[i - 1], line[i])),
            };
            let after = match i {
                _ if i + 1 < n => Some(dir(line[i], line[i + 1])),
                _ if closed => Some(dir(line[0], line[1])),
                _ => None,
            };
            let (a, b) = match (before, after) {
                (Some(a), Some(b)) => (a, b),
                (Some(a), None) | (None, Some(a)) => (a, a),
                (None, None) => ([1.0, 0.0], [1.0, 0.0]),
            };
            // Normals to the right of the way; the corner is where the two
            // moved lines meet, no further than twice the distance.
            let (na, nb) = ([-a[1], a[0]], [-b[1], b[0]]);
            let sum = [na[0] + nb[0], na[1] + nb[1]];
            let dot = (sum[0] * na[0] + sum[1] * na[1]).max(0.5);
            [
                line[i][0] + sum[0] / dot * by,
                line[i][1] + sum[1] / dot * by,
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece() -> Piece {
        Piece {
            min: [0.0, 0.0],
            max: [40.0, 20.0],
            height: 6.0,
            slope: None,
            bottom: None,
            surface: Surface::Paving,
        }
    }

    #[test]
    fn land_too_large_for_one_surface_is_refused_before_it_is_built() {
        let mut ramp = piece();
        ramp.slope = Some(crate::level::new_district::Slope::X(7.));
        for p in [piece(), ramp.clone()] {
            let land = Land::flat(std::slice::from_ref(&p));
            assert_eq!(land.sheets[0].1.positions.len(), vertices(&p));
        }
        assert!(check_size(&[piece(), ramp.clone()]).is_ok());
        ramp.max = [1500., 1500.];
        let error = check_size(&[piece(), ramp.clone()]).unwrap_err();
        assert!(error.to_string().contains("two districts"), "{error}");
        // Each surface is a draw record of its own.
        let mut other = ramp.clone();
        (ramp.max, other.max) = ([800., 600.], [800., 600.]);
        assert!(check_size(&[ramp.clone(), other.clone()]).is_ok());
        ramp.max = [900., 1000.];
        other.max = ramp.max;
        assert!(check_size(&[ramp.clone(), other.clone()]).is_err());
        other.surface = Surface::Grass;
        assert!(check_size(&[ramp, other]).is_ok());
    }

    #[test]
    fn ramps_match_their_endpoints_and_grade_limit() {
        use crate::level::new_district::{MAX_GRADE, Slope};
        let mut plan = crate::level::block::BlockSpec::default()
            .district()
            .unwrap();
        plan.roads.clear();
        plan.land = vec![piece()];
        plan.land[0].slope = Some(Slope::X(9.));
        assert!(plan.land[0].grade() < MAX_GRADE);
        let land = plan.build_land().unwrap();
        for (x, y) in [(0., 6.), (20., 7.5), (40., 9.)] {
            assert!((land.height(x, 5.).unwrap() - y).abs() < 0.001);
        }
        plan.land[0].slope = Some(Slope::Z(5.));
        let land = plan.build_land().unwrap();
        for (z, y) in [(0., 6.), (10., 5.5), (20., 5.)] {
            assert!((land.height(5., z).unwrap() - y).abs() < 0.001);
        }
        plan.land[0].bottom = Some(5.5);
        assert!(plan.build_land().is_err());
        plan.land[0].bottom = None;
        plan.land[0].slope = Some(Slope::Z(9.));
        assert!(plan.build_land().is_err());
        plan.land[0].slope = Some(Slope::Z(f32::NAN));
        assert!(plan.build_land().is_err());
    }

    #[test]
    fn joining_ramps_need_matching_heights_and_continuous_support() {
        use crate::level::new_district::Slope;
        let mut approach = piece();
        approach.slope = Some(Slope::X(8.));
        let mut next = piece();
        next.min[0] = 40.;
        next.max[0] = 80.;
        let roads = [Street::new(vec![[5., 10.], [75., 10.]])];
        let pave = |p: Piece| Land::flat(&[approach.clone(), p]).pave(&roads);
        assert!(
            pave(next.clone())
                .unwrap_err()
                .to_string()
                .contains("height step")
        );
        next.height = 8.;
        pave(next.clone()).unwrap();
        next.min[0] = 42.;
        assert!(pave(next).unwrap_err().to_string().contains("gap"));
    }

    #[test]
    fn the_land_faces_up_and_knows_its_height() {
        let mut land = Land::flat(&[piece()]);
        assert_eq!(land.height(10.0, 10.0), Some(6.0));
        assert_eq!(land.height(50.0, 10.0), None);
        let street = Street::new(vec![[5.0, 10.0], [35.0, 10.0]]);
        land.pave(std::slice::from_ref(&street)).unwrap();
        // The ground stays the ground.
        assert_eq!(land.height(10.0, 10.0), Some(6.0));
        for (surface, s) in &land.sheets {
            for t in &s.triangles {
                let [a, b, c] = t.map(|v| s.positions[v as usize]);
                let u: [f32; 3] = std::array::from_fn(|k| b[k] - a[k]);
                let v: [f32; 3] = std::array::from_fn(|k| c[k] - a[k]);
                let n = [
                    u[1] * v[2] - u[2] * v[1],
                    u[2] * v[0] - u[0] * v[2],
                    u[0] * v[1] - u[1] * v[0],
                ];
                let said = s.normals[t[0] as usize];
                let same: f32 = (0..3).map(|k| n[k] * said[k]).sum();
                assert!(same > 0.0, "{surface:?} {t:?} faces {n:?}, not {said:?}");
            }
        }
        let out = Street::new(vec![[5.0, 10.0], [45.0, 10.0]]);
        assert!(
            land.pave(&[out])
                .unwrap_err()
                .to_string()
                .contains("leaves")
        );
    }

    #[test]
    fn a_line_moved_aside_keeps_its_distance_at_a_corner() {
        let line = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        let moved = offset(&line, false, 2.0);
        assert_eq!(moved, [[0.0, 2.0], [8.0, 2.0], [8.0, 10.0]]);
        let ring = resample(
            &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            true,
            100.0,
        );
        assert_eq!(ring.len(), 5);
        let inner = offset(&ring, true, 1.0);
        assert_eq!(inner[0], [1.0, 1.0]);
        assert_eq!(inner[0], inner[4]);
    }
}
