//! A triangle mesh made simpler for collision: fewer triangles
//! ([`simplify`]), or a few convex pieces that together follow its shape
//! ([`convex_pieces`]).

use std::collections::{BinaryHeap, HashMap};

use super::collision::CollisionMesh;
use super::geometry::convex_hull;

type Vec3 = [f32; 3];

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

// ------------------------------------------------------------ simplification

/// The mesh with equal points joined and triangles without an area left out.
fn welded(mesh: &CollisionMesh) -> CollisionMesh {
    let (lo, hi) = mesh.bounds();
    let size = (0..3).map(|a| hi[a] - lo[a]).fold(0.0f32, f32::max);
    let step = f64::from((size * 1e-5).max(1e-6));
    let mut index: HashMap<[i64; 3], u32> = HashMap::new();
    let mut out = CollisionMesh::default();
    let place: Vec<u32> = mesh
        .positions
        .iter()
        .map(|p| {
            *index
                .entry(p.map(|v| (f64::from(v) / step).round() as i64))
                .or_insert_with(|| {
                    out.positions.push(*p);
                    out.positions.len() as u32 - 1
                })
        })
        .collect();
    for t in &mesh.triangles {
        let t = t.map(|i| place[i as usize]);
        if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
            out.triangles.push(t);
        }
    }
    out
}

/// The error of a point against a set of planes (a symmetric 4×4 matrix).
#[derive(Clone, Copy, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn plane(n: [f64; 3], d: f64, weight: f64) -> Self {
        let [a, b, c] = n;
        Self(
            [
                a * a,
                a * b,
                a * c,
                a * d,
                b * b,
                b * c,
                b * d,
                c * c,
                c * d,
                d * d,
            ]
            .map(|v| v * weight),
        )
    }

    fn add(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a += b;
        }
    }

    fn at(&self, p: Vec3) -> f64 {
        let [x, y, z] = p.map(f64::from);
        let q = &self.0;
        q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9]
    }
}

/// An edge that can be drawn together, the cheapest first.
struct Collapse {
    cost: f64,
    edge: [u32; 2],
    to: Vec3,
    /// Versions of the two vertices the cost is for.
    versions: [u32; 2],
}

impl PartialEq for Collapse {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Collapse {}
impl PartialOrd for Collapse {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Collapse {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| other.edge.cmp(&self.edge))
    }
}

/// The mesh with at most `triangles` triangles (or as few as go without
/// turning a face over): edges are drawn together where that moves the
/// surface least. Equal points are joined first; new points are ends or
/// middles of edges, so the mesh stays inside its own hull.
pub fn simplify(mesh: &CollisionMesh, triangles: usize) -> CollisionMesh {
    let mesh = welded(mesh);
    if mesh.triangles.len() <= triangles {
        return mesh;
    }
    let mut at = mesh.positions.clone();
    let mut faces: Vec<Option<[u32; 3]>> = mesh.triangles.iter().copied().map(Some).collect();
    let mut of: Vec<Vec<u32>> = vec![Vec::new(); at.len()];
    let mut quadrics = vec![Quadric::default(); at.len()];
    let mut sides: HashMap<[u32; 2], (u32, u32)> = HashMap::new();
    let normal = |at: &[Vec3], t: [u32; 3]| -> Vec3 {
        let [a, b, c] = t.map(|i| at[i as usize]);
        cross(sub(b, a), sub(c, a))
    };
    let unit = |n: Vec3| -> Option<([f64; 3], f64)> {
        let n = n.map(f64::from);
        let length = n.iter().map(|v| v * v).sum::<f64>().sqrt();
        (length > 1e-12).then(|| (n.map(|v| v / length), length))
    };
    for (f, t) in mesh.triangles.iter().enumerate() {
        for &v in t {
            of[v as usize].push(f as u32);
        }
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            sides.entry([a.min(b), a.max(b)]).or_insert((0, f as u32)).0 += 1;
        }
        if let Some((n, area)) = unit(normal(&at, *t)) {
            let p = at[t[0] as usize].map(f64::from);
            let d = -(n[0] * p[0] + n[1] * p[1] + n[2] * p[2]);
            let q = Quadric::plane(n, d, area);
            for &v in t {
                quadrics[v as usize].add(&q);
            }
        }
    }
    // An open border stays where it is: a plane through it across its face.
    for (edge, &(count, face)) in &sides {
        if count != 1 {
            continue;
        }
        let [a, b] = edge.map(|v| at[v as usize]);
        let along = sub(b, a);
        let across = cross(along, normal(&at, mesh.triangles[face as usize]));
        if let Some((n, _)) = unit(across) {
            let p = a.map(f64::from);
            let d = -(n[0] * p[0] + n[1] * p[1] + n[2] * p[2]);
            let q = Quadric::plane(n, d, f64::from(dot(along, along)) * 4.0);
            for v in edge {
                quadrics[*v as usize].add(&q);
            }
        }
    }
    let mut versions = vec![0u32; at.len()];
    let candidate = |at: &[Vec3], quadrics: &[Quadric], versions: &[u32], edge: [u32; 2]| {
        let [i, j] = edge.map(|v| v as usize);
        let mut q = quadrics[i];
        q.add(&quadrics[j]);
        let middle = std::array::from_fn(|k| (at[i][k] + at[j][k]) * 0.5);
        let (cost, to) = [at[i], at[j], middle]
            .into_iter()
            .map(|p| (q.at(p).max(0.0), p))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .expect("three places");
        // Of equal costs the shorter edge: a flat face loses its small
        // triangles first.
        let length = sub(at[i], at[j]);
        Collapse {
            cost: cost + f64::from(dot(length, length)) * 1e-9,
            edge,
            to,
            versions: [versions[i], versions[j]],
        }
    };
    let mut edges: Vec<[u32; 2]> = sides.into_keys().collect();
    edges.sort_unstable();
    let mut queue: BinaryHeap<Collapse> = edges
        .into_iter()
        .map(|e| candidate(&at, &quadrics, &versions, e))
        .collect();
    let mut left = mesh.triangles.len();
    while left > triangles {
        let Some(c) = queue.pop() else { break };
        let [i, j] = c.edge.map(|v| v as usize);
        if c.versions != [versions[i], versions[j]] {
            continue;
        }
        // No face may turn over or lose its area.
        let turns = |v: usize, other: usize| {
            of[v].iter().any(|&f| {
                let Some(t) = faces[f as usize] else {
                    return false;
                };
                if t.contains(&(other as u32)) {
                    return false;
                }
                let before = normal(&at, t);
                let moved = t.map(|x| {
                    if x as usize == v {
                        c.to
                    } else {
                        at[x as usize]
                    }
                });
                let after = cross(sub(moved[1], moved[0]), sub(moved[2], moved[0]));
                dot(before, after) <= 0.1 * (dot(before, before) * dot(after, after)).sqrt()
            })
        };
        if turns(i, j) || turns(j, i) {
            continue;
        }
        at[i] = c.to;
        let moved = quadrics[j];
        quadrics[i].add(&moved);
        for f in std::mem::take(&mut of[j]) {
            let Some(t) = &mut faces[f as usize] else {
                continue;
            };
            if t.contains(&(i as u32)) {
                faces[f as usize] = None;
                left -= 1;
                continue;
            }
            for v in t.iter_mut() {
                if *v == j as u32 {
                    *v = i as u32;
                }
            }
            of[i].push(f);
        }
        of[i].retain(|&f| faces[f as usize].is_some());
        versions[i] += 1;
        versions[j] += 1;
        let mut around: Vec<u32> = of[i]
            .iter()
            .filter_map(|&f| faces[f as usize])
            .flatten()
            .filter(|&v| v != i as u32)
            .collect();
        around.sort_unstable();
        around.dedup();
        for v in around {
            let edge = [v.min(i as u32), v.max(i as u32)];
            queue.push(candidate(&at, &quadrics, &versions, edge));
        }
    }
    // Two faces of a fold can end up on the same three points.
    let mut seen = std::collections::HashSet::new();
    let mut out = CollisionMesh::default();
    let mut place = vec![u32::MAX; at.len()];
    for t in faces.into_iter().flatten() {
        let mut key = t;
        key.sort_unstable();
        if !seen.insert(key) {
            continue;
        }
        out.triangles.push(t.map(|v| {
            let p = &mut place[v as usize];
            if *p == u32::MAX {
                *p = out.positions.len() as u32;
                out.positions.push(at[v as usize]);
            }
            *p
        }));
    }
    out
}

// ------------------------------------------------------------ convex pieces

/// Cells along the longest side of the model the solid is counted in.
const CELLS: usize = 40;
/// Triangles the pieces are worked out on.
const WORK_TRIANGLES: usize = 3000;
/// Places tried along each axis for one cut.
const CUTS: usize = 12;
/// A piece is cut while its hull holds this much more than the model, as a
/// part of the hull of the whole model.
const CONCAVE: f32 = 0.008;

/// The model in cells: which are inside it or touched by its surface.
struct Solid {
    lo: Vec3,
    cell: f32,
    dims: [usize; 3],
    /// Full cells before a corner, over all three axes.
    sums: Vec<u32>,
}

impl Solid {
    fn new(mesh: &CollisionMesh) -> Self {
        let (lo, hi) = mesh.bounds();
        let size = [0, 1, 2].map(|a| hi[a] - lo[a]);
        let cell = (size.iter().copied().fold(0.0f32, f32::max) / CELLS as f32).max(1e-4);
        // A row of empty cells around the model.
        let lo = lo.map(|v| v - cell * 1.5);
        let dims = size.map(|s| (s / cell).ceil() as usize + 3);
        let at = |c: [usize; 3]| (c[2] * dims[1] + c[1]) * dims[0] + c[0];
        let mut state = vec![0u8; dims[0] * dims[1] * dims[2]];
        for t in &mesh.triangles {
            let corners = t.map(|i| sub(mesh.positions[i as usize], lo).map(|v| v / cell));
            let from = |a: usize| corners.iter().map(|c| c[a]).fold(f32::MAX, f32::min);
            let to = |a: usize| corners.iter().map(|c| c[a]).fold(f32::MIN, f32::max);
            let range = |a: usize| {
                (from(a).floor().max(0.0) as usize)
                    ..=(to(a).floor().max(0.0) as usize).min(dims[a] - 1)
            };
            for z in range(2) {
                for y in range(1) {
                    for x in range(0) {
                        let i = at([x, y, z]);
                        if state[i] == 0 && touches(&corners, [x, y, z].map(|v| v as f32 + 0.5)) {
                            state[i] = 1;
                        }
                    }
                }
            }
        }
        // What can be reached from a corner outside is not the model.
        let mut stack = vec![[0usize; 3]];
        state[0] = 2;
        while let Some(c) = stack.pop() {
            for a in 0..3 {
                for step in [-1isize, 1] {
                    let Some(v) = c[a].checked_add_signed(step).filter(|&v| v < dims[a]) else {
                        continue;
                    };
                    let mut n = c;
                    n[a] = v;
                    if state[at(n)] == 0 {
                        state[at(n)] = 2;
                        stack.push(n);
                    }
                }
            }
        }
        let wide = dims.map(|d| d + 1);
        let sum_at = |c: [usize; 3]| (c[2] * wide[1] + c[1]) * wide[0] + c[0];
        let mut sums = vec![0u32; wide[0] * wide[1] * wide[2]];
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                let mut row = 0;
                for x in 0..dims[0] {
                    row += u32::from(state[at([x, y, z])] != 2);
                    sums[sum_at([x + 1, y + 1, z + 1])] =
                        row + sums[sum_at([x + 1, y, z + 1])] + sums[sum_at([x + 1, y + 1, z])]
                            - sums[sum_at([x + 1, y, z])];
                }
            }
        }
        Self {
            lo,
            cell,
            dims,
            sums,
        }
    }

    /// Cells of a box that are inside the model or touched by its surface.
    fn full(&self, r: &Region) -> i64 {
        let wide = self.dims.map(|d| d + 1);
        let s =
            |x: usize, y: usize, z: usize| i64::from(self.sums[(z * wide[1] + y) * wide[0] + x]);
        let ([a, b, c], [x, y, z]) = (r.lo, r.hi);
        s(x, y, z) - s(a, y, z) - s(x, b, z) - s(x, y, c) + s(a, b, z) + s(a, y, c) + s(x, b, c)
            - s(a, b, c)
    }

    /// The empty space inside the hull of `points`, all of them in the box:
    /// the cells with their centre in the hull that are outside the model.
    /// Counted in cells and not as a difference of volumes: a cell the
    /// surface goes through counts whole, so thin walls would hide the
    /// opening between them.
    fn empty_in_hull(&self, points: &[Vec3], r: &Region) -> f32 {
        let Some((_, planes)) = convex_hull(&outermost(points)) else {
            return 0.0;
        };
        let mut count = 0.0;
        for z in r.lo[2]..r.hi[2] {
            for y in r.lo[1]..r.hi[1] {
                // The part of this row of centres on the inner side of every
                // plane, in cells.
                let start = self.centre([0, y, z]);
                let (mut from, mut to) = (r.lo[0] as f32, r.hi[0] as f32 - 1.0);
                for p in &planes {
                    let out = dot([p[0], p[1], p[2]], start) + p[3];
                    let slope = p[0] * self.cell;
                    if slope.abs() < 1e-9 {
                        if out > 0.0 {
                            to = -1.0;
                        }
                    } else if slope > 0.0 {
                        to = to.min(-out / slope);
                    } else {
                        from = from.max(-out / slope);
                    }
                }
                let (from, to) = (from.ceil(), to.floor() + 1.0);
                if to <= from {
                    continue;
                }
                let row = Region {
                    lo: [from as usize, y, z],
                    hi: [to as usize, y + 1, z + 1],
                };
                count += to - from - self.full(&row) as f32;
            }
        }
        count * self.cell.powi(3)
    }

    fn centre(&self, c: [usize; 3]) -> Vec3 {
        std::array::from_fn(|a| self.lo[a] + (c[a] as f32 + 0.5) * self.cell)
    }

    fn corner(&self, c: [usize; 3]) -> Vec3 {
        std::array::from_fn(|a| self.lo[a] + c[a] as f32 * self.cell)
    }
}

/// A box of cells.
#[derive(Clone, Copy)]
struct Region {
    lo: [usize; 3],
    hi: [usize; 3],
}

/// Whether a triangle touches the unit cell with this centre (separating axes).
fn touches(corners: &[Vec3; 3], centre: Vec3) -> bool {
    let v = corners.map(|c| sub(c, centre));
    let edges = [sub(v[1], v[0]), sub(v[2], v[1]), sub(v[0], v[2])];
    let apart = |axis: Vec3| {
        let p = v.map(|c| dot(c, axis));
        let reach = 0.5 * axis.iter().map(|a| a.abs()).sum::<f32>() + 1e-5;
        p.iter().all(|&x| x > reach) || p.iter().all(|&x| x < -reach)
    };
    let units = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    if units.iter().any(|&u| apart(u)) || apart(cross(edges[0], edges[1])) {
        return false;
    }
    !edges
        .iter()
        .any(|&e| units.iter().any(|&u| apart(cross(u, e))))
}

/// The points of the surface inside a box: the corners of the triangles cut
/// at its sides.
fn points_in(mesh: &CollisionMesh, lo: Vec3, hi: Vec3) -> Vec<Vec3> {
    let mut out = Vec::new();
    for t in &mesh.triangles {
        let mut polygon: Vec<Vec3> = t.map(|i| mesh.positions[i as usize]).to_vec();
        for a in 0..3 {
            for (limit, sign) in [(lo[a], 1.0f32), (hi[a], -1.0)] {
                let depth = |p: &Vec3| (p[a] - limit) * sign;
                if polygon.iter().all(|p| depth(p) >= 0.0) {
                    continue;
                }
                let mut cut = Vec::with_capacity(polygon.len() + 1);
                for (k, p) in polygon.iter().enumerate() {
                    let q = &polygon[(k + 1) % polygon.len()];
                    let (d, e) = (depth(p), depth(q));
                    if d >= 0.0 {
                        cut.push(*p);
                    }
                    if (d >= 0.0) != (e >= 0.0) {
                        let f = d / (d - e);
                        let mut on: Vec3 = std::array::from_fn(|i| p[i] + (q[i] - p[i]) * f);
                        on[a] = limit;
                        cut.push(on);
                    }
                }
                polygon = cut;
                if polygon.is_empty() {
                    break;
                }
            }
            if polygon.is_empty() {
                break;
            }
        }
        out.extend(polygon);
    }
    out
}

/// The outermost points in some sixty directions: enough to weigh a cut by,
/// and for the hull of a piece.
pub(super) fn outermost(points: &[Vec3]) -> Vec<Vec3> {
    if points.len() <= 62 {
        return points.to_vec();
    }
    let mut chosen: Vec<usize> = Vec::new();
    for x in -2i32..=2 {
        for y in -2i32..=2 {
            for z in -2i32..=2 {
                if x.abs().max(y.abs()).max(z.abs()) != 2 && (x, y, z) != (0, 0, 0) {
                    continue;
                }
                let d = [x as f32, y as f32, z as f32];
                if d == [0.0; 3] || (x * x + y * y + z * z) % 4 == 1 {
                    continue;
                }
                let best = (0..points.len())
                    .max_by(|&a, &b| dot(d, points[a]).total_cmp(&dot(d, points[b])))
                    .expect("there are points");
                if !chosen.contains(&best) {
                    chosen.push(best);
                }
            }
        }
    }
    chosen.into_iter().map(|i| points[i]).collect()
}

/// The volume of a hull given by its vertices and planes.
fn hull_volume(points: &[Vec3]) -> f32 {
    let Some((vertices, planes)) = convex_hull(&outermost(points)) else {
        return 0.0;
    };
    let faces = super::geometry::convex_faces(&vertices, &planes);
    let middle = vertices[0];
    faces
        .triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| sub(faces.positions[i as usize], middle));
            (dot(a, cross(b, c)) / 6.0).abs()
        })
        .sum()
}

/// The points of at most `most` convex pieces that together follow the
/// shape of the mesh: the model is cut across its axes where that takes the
/// most empty space out of the hulls, until they fit or there are `most`.
/// Every piece is the hull of the points; a flat model gives one flat piece.
pub fn convex_pieces(mesh: &CollisionMesh, most: usize) -> Vec<Vec<Vec3>> {
    let mesh = simplify(mesh, WORK_TRIANGLES);
    if mesh.triangles.is_empty() {
        return vec![mesh.positions];
    }
    let solid = Solid::new(&mesh);
    struct Piece {
        region: Region,
        points: Vec<Vec3>,
        /// Empty space in its hull.
        empty: f32,
        done: bool,
    }
    let piece = |region: Region| -> Option<Piece> {
        let points = points_in(&mesh, solid.corner(region.lo), solid.corner(region.hi));
        if points.is_empty() {
            return None;
        }
        let empty = solid.empty_in_hull(&points, &region);
        Some(Piece {
            region,
            points,
            empty,
            done: false,
        })
    };
    let Some(whole) = piece(Region {
        lo: [0; 3],
        hi: solid.dims,
    }) else {
        return vec![mesh.positions];
    };
    let limit = hull_volume(&whole.points) * CONCAVE;
    let mut pieces = vec![whole];
    while pieces.len() < most.max(1) {
        let Some(worst) = (0..pieces.len())
            .filter(|&i| !pieces[i].done && pieces[i].empty > limit)
            .max_by(|&a, &b| pieces[a].empty.total_cmp(&pieces[b].empty))
        else {
            break;
        };
        let region = pieces[worst].region;
        let mut best: Option<(f32, Vec<Piece>)> = None;
        for a in 0..3 {
            let span = region.hi[a] - region.lo[a];
            let step = span.div_ceil(CUTS + 1).max(1);
            for at in ((region.lo[a] + step)..region.hi[a]).step_by(step) {
                let (mut below, mut above) = (region, region);
                below.hi[a] = at;
                above.lo[a] = at;
                let halves: Vec<Piece> = [below, above].into_iter().filter_map(piece).collect();
                let empty: f32 = halves.iter().map(|p| p.empty).sum();
                // A cut that only takes off empty cells says nothing.
                if halves.len() == 2 && best.as_ref().is_none_or(|(e, _)| empty < *e) {
                    best = Some((empty, halves));
                }
            }
        }
        match best {
            Some((empty, halves)) if empty < pieces[worst].empty * 0.98 => {
                pieces.remove(worst);
                pieces.extend(halves);
            }
            _ => pieces[worst].done = true,
        }
    }
    pieces.into_iter().map(|p| p.points).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box as twelve triangles.
    fn add_box(mesh: &mut CollisionMesh, lo: Vec3, hi: Vec3) {
        let corners: Vec<Vec3> = (0..8)
            .map(|i| std::array::from_fn(|a| if i >> a & 1 == 0 { lo[a] } else { hi[a] }))
            .collect();
        let mut triangles = Vec::new();
        for [a, b, c, d] in [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ] {
            triangles.push([a, b, c]);
            triangles.push([a, c, d]);
        }
        mesh.append(&corners, &triangles);
    }

    fn sphere(rings: usize) -> CollisionMesh {
        let mut mesh = CollisionMesh::default();
        let around = rings * 2;
        for r in 0..=rings {
            for s in 0..around {
                let (t, p) = (
                    std::f32::consts::PI * r as f32 / rings as f32,
                    std::f32::consts::TAU * s as f32 / around as f32,
                );
                mesh.positions
                    .push([t.sin() * p.cos(), t.cos(), t.sin() * p.sin()]);
            }
        }
        for r in 0..rings {
            for s in 0..around {
                let at = |r: usize, s: usize| (r * around + s % around) as u32;
                mesh.triangles.push([at(r, s), at(r, s + 1), at(r + 1, s)]);
                mesh.triangles
                    .push([at(r + 1, s), at(r, s + 1), at(r + 1, s + 1)]);
            }
        }
        mesh
    }

    #[test]
    fn a_ball_with_fewer_triangles_is_still_a_ball() {
        let ball = sphere(32);
        let small = simplify(&ball, 300);
        assert!(small.triangles.len() <= 300, "{}", small.triangles.len());
        assert!(small.triangles.len() > 200, "{}", small.triangles.len());
        for p in &small.positions {
            let r = dot(*p, *p).sqrt();
            assert!((0.9..=1.001).contains(&r), "{r}");
        }
        let used: std::collections::HashSet<u32> =
            small.triangles.iter().flatten().copied().collect();
        assert_eq!(used.len(), small.positions.len());
    }

    #[test]
    fn a_flat_face_keeps_its_corners() {
        // A 10x10 sheet of 200 triangles needs two.
        let mut sheet = CollisionMesh::default();
        for y in 0..=10 {
            for x in 0..=10 {
                sheet.positions.push([x as f32, 0.0, y as f32]);
            }
        }
        for y in 0..10u32 {
            for x in 0..10u32 {
                let a = y * 11 + x;
                sheet.triangles.push([a, a + 11, a + 1]);
                sheet.triangles.push([a + 1, a + 11, a + 12]);
            }
        }
        let small = simplify(&sheet, 2);
        assert!(small.triangles.len() <= 8, "{:?}", small.triangles);
        assert_eq!(small.bounds(), sheet.bounds());
        assert_eq!(simplify(&sheet, 500).triangles.len(), 200);
    }

    #[test]
    fn a_table_is_cut_into_its_top_and_its_legs() {
        let mut table = CollisionMesh::default();
        add_box(&mut table, [0.0, 1.0, 0.0], [2.0, 1.1, 1.0]);
        for (x, z) in [(0.0, 0.0), (1.9, 0.0), (0.0, 0.9), (1.9, 0.9)] {
            add_box(&mut table, [x, 0.0, z], [x + 0.1, 1.0, z + 0.1]);
        }
        let whole = hull_volume(&table.positions);
        let pieces = convex_pieces(&table, 16);
        assert!((5..=16).contains(&pieces.len()), "{}", pieces.len());
        let volume: f32 = pieces.iter().map(|p| hull_volume(p)).sum();
        assert!(volume < whole * 0.25, "{volume} of {whole}");
        // Nothing of the model is lost: the pieces reach every corner.
        for corner in &table.positions {
            let near = pieces
                .iter()
                .flatten()
                .map(|p| {
                    let d = sub(*p, *corner);
                    dot(d, d).sqrt()
                })
                .fold(f32::MAX, f32::min);
            assert!(near < 1e-3, "{corner:?} {near}");
        }
        // The room under the table is free.
        let under = [1.0, 0.5, 0.5];
        for p in &pieces {
            let Some((_, planes)) = convex_hull(p) else {
                continue;
            };
            assert!(
                planes
                    .iter()
                    .any(|q| dot([q[0], q[1], q[2]], under) + q[3] > 0.0)
            );
        }
        assert_eq!(convex_pieces(&table, 1).len(), 1);
    }

    /// Two thin walls with an opening between them, 8 m across: the cells
    /// of the surface hold as much as the opening does.
    #[test]
    fn the_opening_of_a_gate_stays_open() {
        let mut gate = CollisionMesh::default();
        add_box(&mut gate, [-4.0, 0.0, -0.3], [-1.2, 3.0, 0.3]);
        add_box(&mut gate, [1.2, 0.0, -0.3], [4.0, 3.0, 0.3]);
        let pieces = convex_pieces(&gate, 16);
        assert_eq!(pieces.len(), 2);
        for p in &pieces {
            let side = p[0][0].signum();
            assert!(p.iter().all(|q| q[0] * side > 1.19), "{p:?}");
        }
        // The same with a beam over it.
        add_box(&mut gate, [-4.0, 3.0, -0.3], [4.0, 3.4, 0.3]);
        let pieces = convex_pieces(&gate, 16);
        for under in [[0.0, 1.0, 0.0], [-0.8, 0.3, 0.0], [0.8, 2.0, 0.0]] {
            for p in &pieces {
                let Some((_, planes)) = convex_hull(p) else {
                    continue;
                };
                assert!(
                    planes
                        .iter()
                        .any(|q| dot([q[0], q[1], q[2]], under) + q[3] > 0.0),
                    "{under:?} in {p:?}"
                );
            }
        }
    }

    #[test]
    fn a_convex_model_is_one_piece_and_a_sheet_stays_flat() {
        let mut cube = CollisionMesh::default();
        add_box(&mut cube, [0.0; 3], [1.0; 3]);
        assert_eq!(convex_pieces(&cube, 16).len(), 1);
        assert_eq!(convex_pieces(&sphere(16), 16).len(), 1);
        let sheet = CollisionMesh {
            positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            triangles: vec![[0, 1, 2]],
            ..Default::default()
        };
        assert_eq!(convex_pieces(&sheet, 16).len(), 1);
    }
}
