//! The model file of a car: which object is which part, and the geometry of
//! every mesh the game wants of a part.

use std::collections::BTreeMap;

use super::bad;
use crate::Result;
use crate::import::objects;
use crate::import::placement::{Bounds, of_points};
use crate::resource::hkx::collision::CollisionMesh;
use crate::resource::hkx::geometry;
use crate::resource::mesh_build::{PartGeometry, smooth_normals};
use crate::scene::Scene;

/// The four wheels: left and right as the driver sees them (left is +X),
/// `f` front, `k` rear.
pub const WHEELS: [&str; 4] = ["wheel_fl", "wheel_fr", "wheel_kl", "wheel_kr"];
/// The part everything that is no other part belongs to.
pub const BODY: &str = "body";

/// How a mesh of a part shows it: the order of the models of a parts
/// database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// `_dmg0`: whole.
    Whole,
    /// `_dmg1`, `_dmg2`: dented.
    Dented,
    /// `_dmg3`: burnt out; the main metamodel draws it far away as well.
    Dead,
    /// `_lod2`: the whole car from 25 metres on.
    Far,
}

impl Level {
    pub fn of_model(index: usize) -> Self {
        match index {
            0 => Self::Whole,
            3 => Self::Dead,
            4 => Self::Far,
            _ => Self::Dented,
        }
    }

    fn of_tag(tag: &str) -> Option<Self> {
        Some(match tag {
            "dmg0" | "intact" | "lod0" | "lod1" => Self::Whole,
            "dmg1" | "dmg2" | "dented" | "damaged" => Self::Dented,
            "dmg3" | "dead" | "destroyed" => Self::Dead,
            "lod2" | "lod3" | "far" => Self::Far,
            _ => return None,
        })
    }
}

/// Geometry with the material of the file it is drawn with.
#[derive(Debug, Clone)]
pub struct Piece {
    pub geometry: PartGeometry,
    /// Index into the materials of the file; one past the last for geometry
    /// without a material.
    pub material: usize,
}

/// An object of the file and the part it became.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ObjectUse {
    pub object: String,
    /// The part; `collision`, `point` and `skip` for what is not drawn.
    pub part: String,
    pub triangles: usize,
}

/// A model file taken apart.
#[derive(Debug, Default)]
pub struct CarModel {
    /// Pieces by part and level.
    pub parts: BTreeMap<String, BTreeMap<Level, Vec<Piece>>>,
    /// Convex pieces of the collision, one per object.
    pub collision: CollisionMesh,
    /// Places of bones and points by lower-case name.
    pub points: BTreeMap<String, [f32; 3]>,
    pub objects: Vec<ObjectUse>,
    pub warnings: Vec<String>,
}

/// The name of a part as the game writes it: `sedan50_01__Door_RL_dmg1` →
/// `door_kl` and the tag `dmg1`.
fn part_name(object: &str) -> (String, Option<Level>) {
    let mut name = objects::untagged(object).to_ascii_lowercase();
    // The number Blender adds to a repeated name.
    if let Some((stem, digits)) = name.rsplit_once('.')
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        name = stem.to_owned();
    }
    if let Some((_, part)) = name.rsplit_once("__") {
        name = part.to_owned();
    }
    let mut level = None;
    if let Some((stem, tag)) = name.rsplit_once('_')
        && let Some(found) = Level::of_tag(tag)
    {
        level = Some(found);
        name = stem.to_owned();
    }
    let name = name.replace([' ', '-'], "_");
    // The game writes `k` for the rear.
    let rear = |stem: &str, side: &str| match side {
        "rl" | "bl" => format!("{stem}_kl"),
        "rr" | "br" => format!("{stem}_kr"),
        "r" | "b" => format!("{stem}_k"),
        _ => format!("{stem}_{side}"),
    };
    let name = match name.rsplit_once('_') {
        Some((stem @ ("wheel" | "door" | "doorwin" | "fender" | "bumper"), side)) => {
            rear(stem, side)
        }
        Some(("window", side @ ("r" | "b"))) => rear("window", side),
        Some(("windshield", "f")) => "windshield".to_owned(),
        _ => name,
    };
    (name, level)
}

/// Whether an object gives a place and is not drawn: `BP_seat_FL`,
/// `JO_door_FL`.
fn is_point(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.starts_with("bp_") || lower.starts_with("jo_")
}

/// The lower-case name of a point, without Blender's number.
fn point_name(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    match lower.rsplit_once('.') {
        Some((stem, digits)) if digits.bytes().all(|b| b.is_ascii_digit()) => stem.to_owned(),
        _ => lower,
    }
}

pub fn bounds_of<'a>(pieces: impl IntoIterator<Item = &'a Piece>) -> Option<Bounds> {
    of_points(
        pieces
            .into_iter()
            .flat_map(|p| p.geometry.positions.iter().copied()),
    )
}

pub fn middle((low, high): Bounds) -> [f32; 3] {
    [0, 1, 2].map(|k| (low[k] + high[k]) / 2.0)
}

impl CarModel {
    /// Takes a scene apart. `known` are the parts of the base: an object of
    /// another name goes to the body.
    pub fn read(scene: &Scene, known: &[String]) -> Result<Self> {
        let mut out = Self::default();
        let mut unknown: Vec<String> = Vec::new();
        for (n, part) in scene.parts.iter().enumerate() {
            // In glTF both the node and its mesh have a name; the one that
            // says something counts.
            let node = scene.part_nodes.get(n).map_or("", String::as_str);
            let says = |name: &str| {
                objects::tag_of(name).is_some()
                    || is_point(name)
                    || known.contains(&part_name(name).0)
            };
            let object = if !node.is_empty() && (says(node) || !says(&part.object)) {
                node
            } else {
                part.object.as_str()
            };
            let triangles = part.geometry.triangles.len();
            let mut used = |name: &str| match out
                .objects
                .iter_mut()
                .find(|o: &&mut ObjectUse| o.object == object)
            {
                Some(o) => {
                    o.triangles += triangles;
                    false
                }
                None => {
                    out.objects.push(ObjectUse {
                        object: object.to_owned(),
                        part: name.to_owned(),
                        triangles,
                    });
                    true
                }
            };
            let tag = objects::tag_of(object).map(|t| t.to_ascii_lowercase());
            match tag.as_deref() {
                Some(objects::SKIP) => {
                    used("skip");
                    continue;
                }
                Some(t) if t == objects::COLLISION || t.ends_with("+collision") => {
                    if used("collision") {
                        out.collision.pieces.push(out.collision.triangles.len());
                    }
                    out.collision
                        .append(&part.geometry.positions, &part.geometry.triangles);
                    continue;
                }
                _ => {}
            }
            if is_point(object) {
                used("point");
                if let Some(b) = of_points(part.geometry.positions.iter().copied()) {
                    out.points.insert(point_name(object), middle(b));
                }
                continue;
            }
            let (mut name, by_name) = part_name(object);
            let level = match tag.as_deref() {
                None => by_name.unwrap_or(Level::Whole),
                Some(t) => Level::of_tag(t).ok_or_else(|| {
                    bad(format!(
                        "object `{object}`: `@{t}` is not one of @dmg1 (dented), @dmg3 (burnt \
                         out), @lod2 (far away), @collision, @skip"
                    ))
                })?,
            };
            if !known.contains(&name) {
                if !unknown.iter().any(|u| u == object) {
                    unknown.push(object.to_owned());
                }
                name = BODY.to_owned();
            }
            used(&name);
            let mut geometry = part.geometry.clone();
            // Every part moves with one bone, which comes from the base.
            geometry.skin = None;
            geometry.uv1 = None;
            if geometry.triangles.is_empty() {
                continue;
            }
            out.parts
                .entry(name)
                .or_default()
                .entry(level)
                .or_default()
                .push(Piece {
                    geometry,
                    material: part.material.unwrap_or(scene.materials.len()),
                });
        }
        for (name, at) in &scene.points {
            if is_point(name) {
                out.points.entry(point_name(name)).or_insert(*at);
            }
        }
        if !unknown.is_empty() && known.len() > 1 {
            out.warnings.push(format!(
                "{} is the name of no part of the base: it belongs to the body. The parts are {}",
                unknown
                    .iter()
                    .map(|n| format!("`{n}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
                known.join(", ")
            ));
        }
        Ok(out)
    }

    fn of(&self, part: &str, level: Level) -> &[Piece] {
        self.parts
            .get(part)
            .and_then(|l| l.get(&level))
            .map_or(&[], Vec::as_slice)
    }

    /// Whether the file has a whole model of `part`.
    pub fn has(&self, part: &str) -> bool {
        !self.of(part, Level::Whole).is_empty()
    }

    /// The box of the whole part.
    pub fn bounds(&self, part: &str) -> Option<Bounds> {
        bounds_of(self.of(part, Level::Whole))
    }

    /// The box of the whole car, wheels too.
    pub fn car_bounds(&self) -> Option<Bounds> {
        bounds_of(self.everything(Level::Whole, true))
    }

    fn everything(&self, level: Level, wheels: bool) -> impl Iterator<Item = &Piece> {
        self.parts
            .iter()
            .filter(move |(name, _)| wheels || !WHEELS.contains(&name.as_str()))
            .filter_map(move |(_, levels)| levels.get(&level))
            .flatten()
    }

    /// The pieces of one mesh of a part. The far and the burnt-out model of
    /// the body are the whole car in one piece, wheels too: from the file
    /// when it has them, else out of all its parts. The other parts are not
    /// drawn then. A part that has no dented model gets dents.
    pub fn pieces(&self, part: &str, level: Level) -> Vec<Piece> {
        match level {
            Level::Whole => self.of(part, level).to_vec(),
            Level::Dented => {
                let own = self.of(part, level);
                if own.is_empty() {
                    dented(self.of(part, Level::Whole))
                } else {
                    own.to_vec()
                }
            }
            Level::Dead | Level::Far => {
                if part != BODY {
                    return Vec::new();
                }
                let own: Vec<Piece> = self.everything(level, true).cloned().collect();
                if !own.is_empty() {
                    return own;
                }
                let whole: Vec<Piece> = self.everything(Level::Whole, true).cloned().collect();
                joined(if level == Level::Dead {
                    dented(&whole)
                } else {
                    whole
                })
            }
        }
    }

    /// The collision: the objects of the file, or the body as few convex
    /// pieces that do not reach under `floor`.
    pub fn collision_mesh(&self, floor: f32) -> CollisionMesh {
        if !self.collision.triangles.is_empty() {
            return self.collision.clone();
        }
        let mut mesh = CollisionMesh::default();
        for piece in self.everything(Level::Whole, false) {
            let lifted: Vec<[f32; 3]> = piece
                .geometry
                .positions
                .iter()
                .map(|p| [p[0], p[1].max(floor), p[2]])
                .collect();
            mesh.append(&lifted, &piece.geometry.triangles);
        }
        mesh
    }

    /// The hull of the car without its wheels, for the shadow meshes.
    pub fn hull(&self) -> Option<PartGeometry> {
        let points: Vec<[f32; 3]> = self
            .everything(Level::Whole, false)
            .flat_map(|p| p.geometry.positions.iter().copied())
            .collect();
        let (vertices, planes) = geometry::convex_hull(&points)?;
        let mesh = geometry::convex_faces(&vertices, &planes);
        (!mesh.triangles.is_empty()).then(|| PartGeometry {
            name: "hull".into(),
            normals: Some(smooth_normals(&mesh.positions, &mesh.triangles)),
            uv0: Some(vec![[0.0; 2]; mesh.positions.len()]),
            positions: mesh.positions,
            triangles: mesh.triangles,
            ..Default::default()
        })
    }
}

/// A triangle too small to see, for a part the car does not have: the game
/// expects a mesh under every slot of the base.
pub fn nothing(at: [f32; 3]) -> PartGeometry {
    const SIZE: f32 = 1e-3;
    PartGeometry {
        name: "nothing".into(),
        positions: vec![
            at,
            [at[0] + SIZE, at[1], at[2]],
            [at[0], at[1], at[2] + SIZE],
        ],
        normals: Some(vec![[0.0, 1.0, 0.0]; 3]),
        uv0: Some(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
        triangles: vec![[0, 1, 2]],
        ..Default::default()
    }
}

/// How deep the dents are, metres.
const DENT: f32 = 0.035;

/// The pieces with dents: points pushed inwards by a smooth pattern of
/// their place, so that neighbouring pieces stay together.
fn dented(pieces: &[Piece]) -> Vec<Piece> {
    pieces
        .iter()
        .map(|piece| {
            let mut piece = piece.clone();
            let g = &mut piece.geometry;
            let normals = match &g.normals {
                Some(n) => n.clone(),
                None => smooth_normals(&g.positions, &g.triangles),
            };
            for (p, n) in g.positions.iter_mut().zip(&normals) {
                let wave = (p[0] * 9.1 + p[1] * 4.3).sin()
                    * (p[1] * 11.7 - p[2] * 3.1).sin()
                    * (p[2] * 7.3 + p[0] * 2.7).sin();
                let depth = DENT * wave.abs().sqrt();
                for k in 0..3 {
                    p[k] -= n[k] * depth;
                }
            }
            g.normals = Some(smooth_normals(&g.positions, &g.triangles));
            g.tangents = None;
            piece
        })
        .collect()
}

/// Pieces with one material become one while a draw record holds them.
fn joined(pieces: Vec<Piece>) -> Vec<Piece> {
    const MOST: usize = 60_000;
    let mut out: Vec<Piece> = Vec::new();
    for mut piece in pieces {
        let g = &mut piece.geometry;
        let n = g.positions.len();
        g.normals
            .get_or_insert_with(|| smooth_normals(&g.positions, &g.triangles));
        g.uv0.get_or_insert_with(|| vec![[0.0; 2]; n]);
        g.tangents = None;
        g.colors = None;
        let same = out
            .iter_mut()
            .find(|o| o.material == piece.material && o.geometry.positions.len() + n <= MOST);
        let Some(into) = same else {
            out.push(piece);
            continue;
        };
        let into = &mut into.geometry;
        let base = into.positions.len() as u32;
        into.positions.append(&mut g.positions);
        if let (Some(a), Some(b)) = (&mut into.normals, &mut g.normals) {
            a.append(b);
        }
        if let (Some(a), Some(b)) = (&mut into.uv0, &mut g.uv0) {
            a.append(b);
        }
        into.triangles
            .extend(g.triangles.iter().map(|t| t.map(|i| i + base)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_parts_are_read_as_people_write_them() {
        for (object, part, level) in [
            ("door_fl", "door_fl", None),
            ("Door_RL", "door_kl", None),
            ("wheel_br.001", "wheel_kr", None),
            (
                "sedan50_01__fender_kl_dmg1",
                "fender_kl",
                Some(Level::Dented),
            ),
            ("sedan50_01__body_lod2", "body", Some(Level::Far)),
            ("windshield_f", "windshield", None),
            ("window_r", "window_k", None),
            ("hood@dmg1", "hood", None),
            ("Bumper-R", "bumper_k", None),
            ("trunk", "trunk", None),
        ] {
            assert_eq!(part_name(object), (part.to_owned(), level), "{object}");
        }
        assert!(is_point("BP_seat_FL") && is_point("jo_door_fl") && !is_point("body"));
    }

    #[test]
    fn pieces_of_one_material_are_joined() {
        let piece = |material, x| Piece {
            geometry: nothing([x, 0.0, 0.0]),
            material,
        };
        let all = joined(vec![piece(0, 0.0), piece(1, 1.0), piece(0, 2.0)]);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].geometry.triangles, vec![[0, 1, 2], [3, 4, 5]]);
        assert_eq!(all[0].geometry.normals.as_ref().unwrap().len(), 6);
    }
}
