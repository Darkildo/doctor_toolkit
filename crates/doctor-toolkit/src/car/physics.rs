//! The collision of a car: the file of the base with the shapes of the new
//! model.
//!
//! A car file holds the body `DynamicObject` (one shape: two or three convex
//! pieces under MOPP code) and a body for each window pane (`window_f`,
//! `window_fl`, …), a convex piece of its own material.

use super::bad;
use super::model::CarModel;
use crate::Result;
use crate::import::placement::Bounds;
use crate::resource::hkx::collision::{CollisionMesh, hull_shape, parts_shape};
use crate::resource::hkx::geometry::bounding_radius;
use crate::resource::hkx::physics::{Physics, Shape};

/// The name of the main body.
pub const BODY: &str = "DynamicObject";
/// Whether a body of the file is the main one: `muscle60_01` calls it
/// `DynamicObject2`.
fn is_main(name: Option<&str>) -> bool {
    name.and_then(|n| n.get(..BODY.len()))
        .is_some_and(|n| n.eq_ignore_ascii_case(BODY))
}

/// Convex pieces the body is cut into when the file has no collision
/// objects: the cars of the game have two or three.
const PIECES: usize = 3;

/// The part of the model that is window body `name`.
fn pane(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "window_f" => "windshield",
        "window_k" => "window_k",
        "window_fl" => "doorwin_fl",
        "window_fr" => "doorwin_fr",
        "window_kl" => "doorwin_kl",
        "window_kr" => "doorwin_kr",
        _ => return None,
    })
}

/// What [`build`] made.
#[derive(Debug, Clone)]
pub struct Built {
    pub data: Vec<u8>,
    /// Convex pieces of the body.
    pub pieces: usize,
}

/// The collision file of `model` after that of the base. The body does not
/// reach under `floor`. A pane the base keeps (`kept`) stays.
pub fn build(
    base: &[u8],
    model: &CarModel,
    floor: f32,
    kept: &dyn Fn(&str) -> bool,
) -> Result<Built> {
    let mut physics = Physics::parse(base)?;
    // A scene of the authoring tool that some files carry; the game reads
    // the bodies.
    physics.other_contents.clear();
    let mesh = model.collision_mesh(floor);
    let (shape, pieces) = body_shape(&mesh)?;
    let mut shape = Some(shape);
    for system in &mut physics.systems {
        system.bodies.retain_mut(|body| {
            let name = body.name.clone().unwrap_or_default();
            if is_main(Some(&name)) {
                if let Some(shape) = shape.take() {
                    body.object_radius = bounding_radius(&shape);
                    body.shape = shape;
                }
                return true;
            }
            let Some(part) = pane(&name) else {
                return true;
            };
            if kept(part) {
                return true;
            }
            let mut points = CollisionMesh::default();
            for piece in model.pieces(part, super::model::Level::Whole) {
                points.append(&piece.geometry.positions, &piece.geometry.triangles);
            }
            // A flat pane has no hull: it is a thin box.
            let shape = (!points.positions.is_empty())
                .then(|| {
                    hull_shape(&points)
                        .or_else(|_| crate::resource::hkx::collision::box_shape(&points))
                        .ok()
                })
                .flatten();
            match shape {
                Some(shape) => {
                    body.object_radius = bounding_radius(&shape);
                    body.shape = shape;
                    true
                }
                // The new car has no such pane.
                None => false,
            }
        });
    }
    if shape.is_some() {
        return Err(bad(format!(
            "the collision of the base has no body `{BODY}`"
        )));
    }
    Ok(Built {
        data: physics.to_bytes()?,
        pieces,
    })
}

fn body_shape(mesh: &CollisionMesh) -> Result<(Shape, usize)> {
    if !mesh.pieces.is_empty() {
        return parts_shape(mesh);
    }
    // Cut here and given as objects, so that there are few of them.
    let mut cut = CollisionMesh::default();
    for points in crate::resource::hkx::decompose::convex_pieces(mesh, PIECES) {
        let first = cut.triangles.len();
        let triangles: Vec<[u32; 3]> = (0..points.len() as u32).map(|i| [i, i, i]).collect();
        cut.pieces.push(first);
        cut.append(&points, &triangles);
    }
    parts_shape(&cut)
}

/// The box of the main body of a collision file.
pub fn body_bounds(data: &[u8]) -> Result<Option<Bounds>> {
    let physics = Physics::parse(data)?;
    let Some(body) = physics.bodies().find(|b| is_main(b.name.as_deref())) else {
        return Ok(None);
    };
    let mesh = crate::resource::hkx::geometry::shape_mesh(&body.shape);
    Ok(crate::import::placement::of_points(
        mesh.positions.into_iter(),
    ))
}
