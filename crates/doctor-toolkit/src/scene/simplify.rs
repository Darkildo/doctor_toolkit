//! A far model made of the near one: fewer triangles of the same shape.
//!
//! Edges are collapsed onto one of their ends, the cheapest first by the
//! quadric error of Garland and Heckbert, so that no new vertex appears and
//! normals, UVs, skin and shape keys stay those of the model. An open edge
//! moves only along itself, a seam of the UVs or normals only when both its
//! sides can go, a vertex other parts share stays, and a collapse that turns
//! a triangle over is not made.

use std::collections::HashMap;

use super::{Scene, ScenePart};
use crate::import::objects;
use crate::resource::mesh_build::PartGeometry;
use crate::{Error, Result};

/// How far the surface may move, against the size of the object. A far model
/// is seen from ten sizes away and more: this is about a pixel or two there.
const MOST_ERROR: f64 = 0.03;

/// Weight of the planes that hold open edges in place.
const BORDER: f64 = 10.0;

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Sum of squared distances to planes, weighted.
#[derive(Debug, Clone, Copy, Default)]
struct Quadric {
    a: [f64; 6],
    b: V3,
    c: f64,
    weight: f64,
}

impl Quadric {
    fn plane(normal: V3, at: V3, weight: f64) -> Self {
        let [x, y, z] = normal;
        let d = -dot(normal, at);
        Self {
            a: [x * x, x * y, x * z, y * y, y * z, z * z].map(|v| v * weight),
            b: [x * d, y * d, z * d].map(|v| v * weight),
            c: d * d * weight,
            weight,
        }
    }

    fn add(&mut self, o: &Self) {
        for (a, b) in self.a.iter_mut().zip(o.a) {
            *a += b;
        }
        for (a, b) in self.b.iter_mut().zip(o.b) {
            *a += b;
        }
        self.c += o.c;
        self.weight += o.weight;
    }

    /// Mean squared distance of a point.
    fn at(&self, p: V3) -> f64 {
        let [x, y, z] = p;
        let a = &self.a;
        let v = a[0] * x * x
            + 2.0 * a[1] * x * y
            + 2.0 * a[2] * x * z
            + a[3] * y * y
            + 2.0 * a[4] * y * z
            + a[5] * z * z
            + 2.0 * dot(self.b, p)
            + self.c;
        v.abs() / self.weight.max(1e-30)
    }
}

/// `g` with about `share` of its triangles, moved by no more than `error`
/// (in its units). `fixed` says which positions stay.
fn simplify(
    g: &PartGeometry,
    share: f64,
    error: f64,
    fixed: &dyn Fn([f32; 3]) -> bool,
) -> PartGeometry {
    // Vertices at one place are one point of the surface.
    let mut places: HashMap<[u32; 3], usize> = HashMap::new();
    let place: Vec<usize> = (g.positions.iter())
        .map(|p| {
            let next = places.len();
            // Zero has two signs.
            *places.entry(p.map(|v| (v + 0.0).to_bits())).or_insert(next)
        })
        .collect();
    let count = places.len();
    let mut at = vec![[0.0f64; 3]; count];
    let mut stays = vec![false; count];
    for (v, &p) in place.iter().enumerate() {
        at[p] = g.positions[v].map(f64::from);
        stays[p] |= fixed(g.positions[v]);
    }
    let mut triangles: Vec<[u32; 3]> = (g.triangles.iter().copied())
        .filter(|t| distinct(t.map(|i| place[i as usize])))
        .collect();
    let normal = |t: [usize; 3], at: &[V3]| cross(sub(at[t[1]], at[t[0]]), sub(at[t[2]], at[t[0]]));

    let mut quadrics = vec![Quadric::default(); count];
    for t in &triangles {
        let t = t.map(|i| place[i as usize]);
        let n = normal(t, &at);
        let area = dot(n, n).sqrt();
        if area > 0.0 {
            let q = Quadric::plane(n.map(|v| v / area), at[t[0]], area);
            for p in t {
                quadrics[p].add(&q);
            }
        }
    }
    let edges = |triangles: &[[u32; 3]]| {
        let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
        for t in triangles {
            let t = t.map(|i| place[i as usize]);
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                *edges.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        edges
    };
    // Open edges are held by planes across the surface.
    let first = edges(&triangles);
    for t in &triangles {
        let t = t.map(|i| place[i as usize]);
        let n = normal(t, &at);
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if first[&(a.min(b), a.max(b))] == 1 {
                let along = sub(at[b], at[a]);
                let across = cross(along, n);
                let length = dot(across, across).sqrt();
                if length > 0.0 {
                    let q = Quadric::plane(
                        across.map(|v| v / length),
                        at[a],
                        dot(along, along) * BORDER,
                    );
                    quadrics[a].add(&q);
                    quadrics[b].add(&q);
                }
            }
        }
    }

    let target = ((triangles.len() as f64) * share).ceil() as usize;
    while triangles.len() > target {
        let open = edges(&triangles);
        let mut border = vec![false; count];
        let mut tangled = vec![false; count];
        for (&(a, b), &n) in &open {
            for p in [a, b] {
                border[p] |= n == 1;
                tangled[p] |= n > 2;
            }
        }
        let mut around: Vec<Vec<u32>> = vec![Vec::new(); count];
        for (i, t) in triangles.iter().enumerate() {
            for &v in t {
                around[place[v as usize]].push(i as u32);
            }
        }
        let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
        for (&(a, b), &n) in &open {
            let best = [(a, b), (b, a)]
                .into_iter()
                .filter(|&(from, _)| !stays[from] && !tangled[from] && (!border[from] || n == 1))
                .map(|(from, to)| {
                    let mut q = quadrics[from];
                    q.add(&quadrics[to]);
                    (q.at(at[to]), from, to)
                })
                .min_by(|x, y| x.0.total_cmp(&y.0));
            candidates.extend(best.filter(|c| c.0 <= error * error));
        }
        // The order does not depend on the hash map.
        candidates.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
        let mut touched = vec![false; count];
        let mut into: HashMap<u32, u32> = HashMap::new();
        let mut left = triangles.len();
        for (_, from, to) in candidates {
            if left <= target {
                break;
            }
            if touched[from] || touched[to] {
                continue;
            }
            // Every vertex of the place needs one of the other place it has
            // an edge with: the sides of a seam stay apart.
            let mut pairs: Vec<(u32, u32)> = Vec::new();
            let mut gone = 0;
            let near = |p: usize| -> std::collections::BTreeSet<usize> {
                (around[p].iter())
                    .flat_map(|&i| triangles[i as usize])
                    .map(|v| place[v as usize])
                    .filter(|&n| n != from && n != to)
                    .collect()
            };
            // A place next to both ends and not in a triangle with them would
            // get two triangles on one another.
            let both = near(from).intersection(&near(to)).count();
            let mut good = true;
            for &i in &around[from] {
                let t = triangles[i as usize];
                let own = *(t.iter().find(|&&v| place[v as usize] == from)).expect("its triangle");
                match t.iter().find(|&&v| place[v as usize] == to) {
                    Some(&other) => {
                        gone += 1;
                        if !pairs.contains(&(own, other)) {
                            pairs.push((own, other));
                        }
                    }
                    None => {
                        let old = t.map(|v| place[v as usize]);
                        let new = old.map(|p| if p == from { to } else { p });
                        let (n0, n1) = (normal(old, &at), normal(new, &at));
                        // A quarter of a turn is as wrong as turned over.
                        let size = (dot(n0, n0) * dot(n1, n1)).sqrt();
                        good &= dot(n0, n1) > 0.25 * size;
                    }
                }
            }
            good &= both <= gone;
            let sides: Vec<u32> = around[from]
                .iter()
                .flat_map(|&i| triangles[i as usize])
                .filter(|&v| place[v as usize] == from)
                .collect();
            good &= sides
                .iter()
                .all(|v| pairs.iter().filter(|p| p.0 == *v).count() == 1);
            if !good {
                continue;
            }
            for &i in around[from].iter().chain(&around[to]) {
                for v in triangles[i as usize] {
                    touched[place[v as usize]] = true;
                }
            }
            into.extend(pairs);
            let q = quadrics[from];
            quadrics[to].add(&q);
            left -= gone;
        }
        if into.is_empty() {
            break;
        }
        for t in &mut triangles {
            *t = t.map(|v| into.get(&v).copied().unwrap_or(v));
        }
        triangles.retain(|t| distinct(t.map(|i| place[i as usize])));
    }
    used_vertices(g, triangles)
}

fn distinct(t: [usize; 3]) -> bool {
    t[0] != t[1] && t[1] != t[2] && t[0] != t[2]
}

/// The part with these triangles and the vertices they use.
fn used_vertices(g: &PartGeometry, mut triangles: Vec<[u32; 3]>) -> PartGeometry {
    let mut place: HashMap<u32, u32> = HashMap::new();
    let mut kept: Vec<usize> = Vec::new();
    for v in triangles.iter_mut().flatten() {
        *v = *place.entry(*v).or_insert_with(|| {
            kept.push(*v as usize);
            kept.len() as u32 - 1
        });
    }
    fn pick<T: Copy>(list: &[T], kept: &[usize]) -> Vec<T> {
        kept.iter().map(|&i| list[i]).collect()
    }
    let some = |l: &Option<Vec<[f32; 2]>>| l.as_ref().map(|l| pick(l, &kept));
    PartGeometry {
        name: g.name.clone(),
        material_hash: g.material_hash,
        positions: pick(&g.positions, &kept),
        normals: g.normals.as_ref().map(|l| pick(l, &kept)),
        tangents: g.tangents.as_ref().map(|l| pick(l, &kept)),
        uv0: some(&g.uv0),
        uv1: some(&g.uv1),
        colors: g.colors.as_ref().map(|l| pick(l, &kept)),
        skin: g.skin.as_ref().map(|l| pick(l, &kept)),
        triangles,
        // Nobody sees a face change its shape from there.
        morphs: Vec::new(),
    }
}

/// A level to make: `lod2=25` is the object `…@lod2` with a quarter of the
/// triangles of the near one.
#[derive(Debug, Clone, PartialEq)]
pub struct MadeLevel {
    /// What stands after the `@`.
    pub tag: String,
    /// Part of the triangles, 0 to 1.
    pub share: f64,
}

impl std::str::FromStr for MadeLevel {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let wrong = || {
            Error::InvalidArgument(format!(
                "`{text}`: write the level and the percent of triangles left, `lod1=25`"
            ))
        };
        let (tag, share) = text.split_once('=').ok_or_else(wrong)?;
        let tag = tag.trim().trim_start_matches(objects::MARK);
        let percent: f64 = share
            .trim()
            .trim_end_matches('%')
            .parse()
            .map_err(|_| wrong())?;
        if tag.is_empty() || !(0.1..=100.0).contains(&percent) {
            return Err(wrong());
        }
        Ok(Self {
            tag: tag.to_owned(),
            share: percent / 100.0,
        })
    }
}

/// Adds a far model to the scene for each of `levels`: the objects of the
/// near one, those named for nothing, for the intact object or for one of
/// `near` (what the model calls that state), with fewer triangles. Returns a line for each: what was made of what.
///
/// `assign` says what objects are for, before their names
/// ([`crate::import::model::ImportOptions::assign`]).
pub fn add_levels(
    scene: &mut Scene,
    levels: &[MadeLevel],
    assign: &[(String, String)],
    near: &[String],
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let tags: HashMap<String, Option<String>> = (objects::of_scene(scene, assign).into_iter())
        .map(|o| (o.name, o.tag))
        .collect();
    let tag_of = |p: &ScenePart| tags.get(&p.object).cloned().flatten();
    let words = || {
        ["intact", "lod0"]
            .into_iter()
            .chain(near.iter().map(String::as_str))
    };
    let near: Vec<ScenePart> = (scene.parts.iter())
        .filter(|p| tag_of(p).is_none_or(|tag| words().any(|t| tag.eq_ignore_ascii_case(t))))
        .cloned()
        .collect();
    for level in levels {
        let same = |p: &ScenePart| tag_of(p).is_some_and(|t| t.eq_ignore_ascii_case(&level.tag));
        if scene.parts.iter().any(same) {
            return Err(Error::InvalidArgument(format!(
                "the file has an object for `{0}` already (`…@{0}`): there is nothing to make",
                level.tag
            )));
        }
        if near.is_empty() {
            return Err(Error::InvalidArgument(format!(
                "the file has no object of the near model to make `{}` of",
                level.tag
            )));
        }
        // Parts meet along materials and objects: what they share stays.
        let mut owner: HashMap<[u32; 3], usize> = HashMap::new();
        const SHARED: usize = usize::MAX;
        let mut low = [f32::INFINITY; 3];
        let mut high = [f32::NEG_INFINITY; 3];
        for (i, part) in near.iter().enumerate() {
            for p in &part.geometry.positions {
                let place = owner.entry(p.map(|v| (v + 0.0).to_bits())).or_insert(i);
                if *place != i {
                    *place = SHARED;
                }
                for k in 0..3 {
                    low[k] = low[k].min(p[k]);
                    high[k] = high[k].max(p[k]);
                }
            }
        }
        let size = (0..3)
            .map(|k| f64::from(high[k] - low[k]))
            .fold(0.0, f64::max);
        let fixed = |p: [f32; 3]| owner.get(&p.map(|v| (v + 0.0).to_bits())) == Some(&SHARED);
        let (mut before, mut after) = (0, 0);
        for part in &near {
            let geometry = simplify(&part.geometry, level.share, size * MOST_ERROR, &fixed);
            before += part.geometry.triangles.len();
            after += geometry.triangles.len();
            let untagged = objects::untagged(&part.object);
            scene.parts.push(ScenePart {
                name: format!("{}@{}", objects::untagged(&part.name), level.tag),
                object: format!("{untagged}@{}", level.tag),
                material: part.material,
                geometry,
            });
        }
        notes.push(format!(
            "`{}`: made of the near model, {after} of its {before} triangles",
            level.tag
        ));
        if after as f64 > before as f64 * level.share * 1.3 + 8.0 {
            scene.warnings.push(format!(
                "`{}` has {after} triangles, not {}: fewer would change the shape",
                level.tag,
                (before as f64 * level.share).ceil()
            ));
        }
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed ball with a UV seam, `n` by `n`.
    fn ball(n: usize) -> PartGeometry {
        let mut g = PartGeometry {
            name: "ball".into(),
            uv0: Some(Vec::new()),
            normals: Some(Vec::new()),
            ..Default::default()
        };
        for y in 0..=n {
            for x in 0..=n {
                let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
                // The seam and the poles are exact.
                let a = if x == n {
                    0.0
                } else {
                    u * std::f32::consts::TAU
                };
                let r = if y == 0 || y == n {
                    0.0
                } else {
                    (v * std::f32::consts::PI).sin()
                };
                let p = [r * a.cos(), (v * std::f32::consts::PI).cos(), r * a.sin()];
                g.positions.push(p);
                g.normals.as_mut().unwrap().push(p);
                g.uv0.as_mut().unwrap().push([u, v]);
            }
        }
        let w = n as u32 + 1;
        for y in 0..n as u32 {
            for x in 0..n as u32 {
                let i = y * w + x;
                g.triangles.push([i, i + 1, i + w]);
                g.triangles.push([i + 1, i + w + 1, i + w]);
            }
        }
        g
    }

    fn volume(g: &PartGeometry) -> f64 {
        (g.triangles.iter())
            .map(|t| {
                let [a, b, c] = t.map(|i| g.positions[i as usize].map(f64::from));
                dot(a, cross(b, c)) / 6.0
            })
            .sum::<f64>()
            .abs()
    }

    #[test]
    fn a_ball_keeps_its_shape_and_its_seam() {
        let g = ball(32);
        let far = simplify(&g, 0.15, 0.06, &|_| false);
        let share = far.triangles.len() as f64 / g.triangles.len() as f64;
        assert!((0.1..0.2).contains(&share), "{share}");
        assert!((volume(&far) / volume(&g) - 1.0).abs() < 0.08);
        // Closed as before, and no triangle goes round the texture.
        let mut open: HashMap<([u32; 3], [u32; 3]), i32> = HashMap::new();
        for t in &far.triangles {
            for k in 0..3 {
                let p = |i: usize| far.positions[t[i % 3] as usize].map(|v| (v + 0.0).to_bits());
                let (a, b) = (p(k), p(k + 1));
                *open.entry(if a < b { (a, b) } else { (b, a) }).or_default() +=
                    if a < b { 1 } else { -1 };
            }
        }
        assert!(open.values().all(|&n| n == 0));
        let uv = far.uv0.as_ref().unwrap();
        for t in &far.triangles {
            let us = t.map(|i| uv[i as usize][0]);
            let wide =
                us.iter().copied().fold(0.0, f32::max) - us.iter().copied().fold(1.0, f32::min);
            assert!(wide < 0.6, "{us:?}");
        }
        assert_eq!(simplify(&g, 0.15, 0.06, &|_| false), far);
    }

    #[test]
    fn a_plate_keeps_its_outline_and_a_shared_edge_stays() {
        let n = 10u32;
        let mut g = PartGeometry::default();
        for y in 0..=n {
            for x in 0..=n {
                g.positions.push([x as f32, y as f32, 0.0]);
            }
        }
        for y in 0..n {
            for x in 0..n {
                let i = y * (n + 1) + x;
                g.triangles.push([i, i + 1, i + n + 1]);
                g.triangles.push([i + 1, i + n + 2, i + n + 1]);
            }
        }
        let area = |g: &PartGeometry| -> f64 {
            (g.triangles.iter())
                .map(|t| {
                    let [a, b, c] = t.map(|i| g.positions[i as usize].map(f64::from));
                    cross(sub(b, a), sub(c, a))[2] / 2.0
                })
                .sum()
        };
        let far = simplify(&g, 0.02, 0.01, &|_| false);
        assert!(far.triangles.len() <= 6, "{}", far.triangles.len());
        assert!((area(&far) - 100.0).abs() < 1e-6);
        // The left edge belongs to a neighbour too.
        let far = simplify(&g, 0.02, 0.01, &|p| p[0] == 0.0);
        let left = far.positions.iter().filter(|p| p[0] == 0.0).count();
        assert_eq!(left, 11);
        assert!((area(&far) - 100.0).abs() < 1e-6);
    }

    #[test]
    fn a_level_is_read_and_added() {
        assert!("lod1".parse::<MadeLevel>().is_err());
        assert!("lod1=0".parse::<MadeLevel>().is_err());
        let level: MadeLevel = "@lod1=20%".parse().unwrap();
        let mut scene = Scene {
            parts: vec![ScenePart {
                name: "ball".into(),
                object: "ball@intact".into(),
                material: Some(0),
                geometry: ball(24),
            }],
            ..Default::default()
        };
        let notes = add_levels(&mut scene, std::slice::from_ref(&level), &[], &[]).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(scene.parts[1].object, "ball@lod1");
        assert_eq!(scene.parts[1].material, Some(0));
        assert!(
            scene.parts[1].geometry.triangles.len() < scene.parts[0].geometry.triangles.len() / 4
        );
        // Not twice.
        assert!(add_levels(&mut scene, &[level], &[], &[]).is_err());
    }
}
