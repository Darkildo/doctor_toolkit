//! Collision (`hkx`) as a document: the rigid bodies with their place, mass
//! and surface, and the shape of each — a box, a sphere, a capsule, a
//! cylinder, a convex hull by its points, shapes put together or moved.
//!
//! ```json
//! {
//!   "materials": [ { "surface": 2, "layers": "#01ff0000", "words": [34, 0, 0, 0, 0, 0] } ],
//!   "bodies": [
//!     { "id": 0, "name": "bin", "motion": "box", "mass": 20, "material": 1, "friction": 0.5, "bounce": 0.4, "position": [0, 0, 0],
//!       "shape": { "type": "box", "size": [1, 0.5, 1], "margin": 0.05 } }
//!   ]
//! }
//! ```
//!
//! The document is written over the data it was made from: `id` is the
//! number of the body there. A body without an `id` is new, two bodies with
//! one `id` are copies, a body that is left out is gone. What the document
//! does not say (the triangles and the search code of a mesh, solver
//! settings) stays as it was as long as its body or shape does.
//!
//! A mesh is shown by its size only. `offset` and `scale` move and resize
//! it, `model` puts the triangles of a model file in its place, as `kind`
//! says (`mesh`, `simple`, `parts`, `hull`, `box`).

use serde::{Deserialize, Serialize};

use super::Files;
use super::tree::{Bits, Real};
use crate::resource::hkx::Packfile;
use crate::resource::hkx::collision::{self, CollisionKind, CollisionMesh};
use crate::resource::hkx::geometry::{convex_radius, shape_mesh};
use crate::resource::hkx::mopp;
use crate::resource::hkx::physics::{
    EaMaterial, MOTION_FIXED, PROPERTY_MATERIAL, Physics, Property, RigidBody, Shape, ShapeKind,
};
use crate::{Error, Result};

type Three = [Real; 3];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollisionDoc {
    /// What the bodies are made of; `material` of a body is a number in
    /// this list, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    materials: Option<Vec<Option<MaterialDoc>>>,
    bodies: Vec<BodyDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialDoc {
    /// The kind of surface: its sounds and effects.
    surface: u32,
    /// The layers this collides with, a bit for each.
    layers: Bits,
    /// The other words; their meaning is not known.
    words: [u32; 6],
}

fn zero(system: &usize) -> bool {
    *system == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BodyDoc {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// The physics system it belongs to; nearly all files have one.
    #[serde(default, skip_serializing_if = "zero")]
    system: usize,
    /// `fixed`, `box` or `sphere` (moves, with that kind of inertia),
    /// `keyframed` (moved by the game).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mass: Option<Real>,
    /// Number in `materials`, from 1; -1: every piece of the shape has its
    /// own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    material: Option<i32>,
    friction: Real,
    bounce: Real,
    position: Three,
    /// The directions of the axes of the body, when it is turned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    axes: Option<[Three; 3]>,
    /// Instead of `axes`: turns about x, y and z, one after another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    degrees: Option<Three>,
    shape: ShapeDoc,
}

/// The margin of the game's own shapes, for one that does not give it.
fn usual_margin() -> Real {
    Real(0.05)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ShapeDoc {
    Sphere {
        radius: Real,
    },
    Box {
        /// Without the margin, which goes around it.
        size: Three,
        #[serde(default = "usual_margin")]
        margin: Real,
    },
    Capsule {
        radius: Real,
        from: Three,
        to: Three,
    },
    Cylinder {
        radius: Real,
        from: Three,
        to: Three,
        #[serde(default = "usual_margin")]
        margin: Real,
    },
    /// The convex hull of the points.
    Convex {
        #[serde(default = "usual_margin")]
        margin: Real,
        points: Vec<Three>,
    },
    Moved {
        position: Three,
        /// Of the pair, when it is not that of the shape.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<Real>,
        shape: Box<ShapeDoc>,
    },
    Turned {
        position: Three,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axes: Option<[Three; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        degrees: Option<Three>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin: Option<Real>,
        shape: Box<ShapeDoc>,
    },
    List {
        /// Whether the pieces are looked up through a search tree (MOPP).
        #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
        tree: bool,
        shapes: Vec<ShapeDoc>,
    },
    Mesh {
        #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
        tree: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        triangles: Option<usize>,
        /// Convex shapes among the triangles.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pieces: Option<usize>,
        /// The bounds, to know it by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        low: Option<Three>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        high: Option<Three>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<Three>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<Three>,
        /// A model file (glTF, OBJ, FBX) to take the triangles of.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// What is made of the model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
    },
}

fn yes() -> bool {
    true
}

fn wrong(why: impl Into<String>) -> Error {
    Error::InvalidArgument(why.into())
}

fn reals(v: &[f32]) -> Three {
    [Real(v[0]), Real(v[1]), Real(v[2])]
}

fn floats(v: &Three) -> [f32; 3] {
    [v[0].0, v[1].0, v[2].0]
}

/// The motion types of the game's bodies.
const MOTIONS: [(u8, &str); 4] = [
    (MOTION_FIXED, "fixed"),
    (4, "box"),
    (2, "sphere"),
    (6, "keyframed"),
];

fn motion_text(motion: u8) -> String {
    MOTIONS
        .iter()
        .find(|(m, _)| *m == motion)
        .map_or_else(|| motion.to_string(), |(_, name)| (*name).to_owned())
}

/// The mass as it is shown: the resource has 1 / mass, which seldom gives
/// back the number that was meant.
fn shown_mass(body: &RigidBody) -> Option<Real> {
    let mass = f64::from(body.mass()?);
    let digits = 10f64.powi(5 - mass.log10().ceil() as i32);
    Some(Real(((mass * digits).round() / digits) as f32))
}

fn body_material(body: &RigidBody) -> Option<i32> {
    body.properties
        .iter()
        .find(|p| p.key == PROPERTY_MATERIAL)
        .map(|p| p.value as u32 as i32)
}

const STRAIGHT: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn axes_doc(axes: [[f32; 3]; 3]) -> Option<[Three; 3]> {
    let same = |a: &[[f32; 3]; 3]| a.map(|r| r.map(f32::to_bits));
    (same(&axes) != same(&STRAIGHT)).then(|| axes.map(|a| reals(&a)))
}

/// The axes `axes` or `degrees` describe.
fn axes_of(axes: Option<&[Three; 3]>, degrees: Option<&Three>) -> Result<[[f32; 3]; 3]> {
    if let Some(turn) = degrees {
        let [x, y, z] = floats(turn).map(|d| d.to_radians());
        let spin = |v: [f32; 3], a: usize, angle: f32| {
            let (b, c) = ((a + 1) % 3, (a + 2) % 3);
            let (s, k) = angle.sin_cos();
            let mut r = v;
            r[b] = v[b] * k - v[c] * s;
            r[c] = v[b] * s + v[c] * k;
            r
        };
        return Ok(STRAIGHT.map(|v| spin(spin(spin(v, 0, x), 1, y), 2, z)));
    }
    let Some(axes) = axes else {
        return Ok(STRAIGHT);
    };
    let axes = [0, 1, 2].map(|k| floats(&axes[k]));
    let dot = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| a[i] * b[i]).sum::<f32>();
    for k in 0..3 {
        let next = axes[(k + 1) % 3];
        if (dot(axes[k], axes[k]) - 1.0).abs() > 0.01 || dot(axes[k], next).abs() > 0.01 {
            return Err(wrong(
                "axes: three directions of length 1 at right angles are expected; write \
                 `degrees` instead",
            ));
        }
    }
    Ok(axes)
}

/// The bounds of a shape with its margin.
fn bounds(shape: &Shape) -> Option<([f32; 3], [f32; 3])> {
    let (lo, hi) = shape_mesh(shape).bounds()?;
    let r = convex_radius(shape);
    Some((lo.map(|v| v - r), hi.map(|v| v + r)))
}

/// What is under the search tree of a shape, and whether there is one.
fn inner(shape: &Shape) -> (&Shape, bool) {
    match &shape.kind {
        ShapeKind::Mopp { child, .. } => (child, true),
        _ => (shape, false),
    }
}

fn shape_doc(shape: &Shape) -> Result<ShapeDoc> {
    let (shape, tree) = inner(shape);
    let margin_of = |radius: f32, child: &Shape| {
        let own = match &child.kind {
            ShapeKind::Sphere { radius } | ShapeKind::Capsule { radius, .. } => *radius,
            _ => convex_radius(child),
        };
        (radius.to_bits() != own.to_bits()).then_some(Real(radius))
    };
    let doc = match &shape.kind {
        ShapeKind::List { children, .. } => ShapeDoc::List {
            tree,
            shapes: children.iter().map(shape_doc).collect::<Result<_>>()?,
        },
        ShapeKind::SimpleMesh { .. } | ShapeKind::ExtendedMesh(_) => {
            let mesh = shape_mesh(shape);
            let (triangles, pieces) = match &shape.kind {
                ShapeKind::ExtendedMesh(m) => (
                    m.triangle_subparts.iter().map(|p| p.indices.len()).sum(),
                    m.shape_subparts.iter().map(|p| p.shapes.len()).sum(),
                ),
                ShapeKind::SimpleMesh { triangles, .. } => (triangles.len(), 0),
                _ => (0, 0),
            };
            let bounds = mesh.bounds();
            ShapeDoc::Mesh {
                tree,
                triangles: Some(triangles),
                pieces: (pieces > 0).then_some(pieces),
                low: bounds.map(|(lo, _)| reals(&lo)),
                high: bounds.map(|(_, hi)| reals(&hi)),
                scale: None,
                offset: None,
                model: None,
                kind: None,
            }
        }
        _ if tree => return Err(wrong("a search tree over a single shape")),
        ShapeKind::Sphere { radius } => ShapeDoc::Sphere {
            radius: Real(*radius),
        },
        ShapeKind::Box {
            radius,
            half_extents,
        } => ShapeDoc::Box {
            size: reals(half_extents).map(|v| Real(v.0 * 2.0)),
            margin: Real(*radius),
        },
        ShapeKind::Capsule { radius, a, b } => ShapeDoc::Capsule {
            radius: Real(*radius),
            from: reals(a),
            to: reals(b),
        },
        ShapeKind::Cylinder {
            radius,
            cylinder_radius,
            a,
            b,
        } => ShapeDoc::Cylinder {
            radius: Real(*cylinder_radius),
            from: reals(a),
            to: reals(b),
            margin: Real(*radius),
        },
        ShapeKind::ConvexVertices {
            radius, vertices, ..
        } => ShapeDoc::Convex {
            margin: Real(*radius),
            points: vertices.iter().map(|v| reals(v)).collect(),
        },
        ShapeKind::ConvexTranslate {
            radius,
            translation,
            child,
        } => ShapeDoc::Moved {
            position: reals(translation),
            margin: margin_of(*radius, child),
            shape: Box::new(shape_doc(child)?),
        },
        ShapeKind::ConvexTransform {
            radius,
            transform,
            child,
        } => ShapeDoc::Turned {
            position: reals(&transform[3]),
            axes: axes_doc([0, 1, 2].map(|k| [0, 1, 2].map(|a| transform[k][a]))),
            degrees: None,
            margin: margin_of(*radius, child),
            shape: Box::new(shape_doc(child)?),
        },
        ShapeKind::Mopp { .. } => return Err(wrong("a search tree in a search tree")),
    };
    Ok(doc)
}

fn body_doc(id: usize, system: usize, body: &RigidBody) -> Result<BodyDoc> {
    Ok(BodyDoc {
        id: Some(id),
        name: body.name.clone(),
        system,
        motion: Some(motion_text(body.motion_type)),
        mass: shown_mass(body),
        material: body_material(body),
        friction: Real(body.friction),
        bounce: Real(body.restitution),
        position: reals(&body.translation),
        axes: axes_doc(body.rotation),
        degrees: None,
        shape: shape_doc(&body.shape)?,
    })
}

fn document(physics: &Physics) -> Result<CollisionDoc> {
    let bodies = physics
        .systems
        .iter()
        .enumerate()
        .flat_map(|(s, system)| system.bodies.iter().map(move |b| (s, b)))
        .enumerate()
        .map(|(id, (system, body))| body_doc(id, system, body))
        .collect::<Result<_>>()?;
    let materials = physics.materials.as_ref().map(|list| {
        list.iter()
            .map(|m| {
                m.map(|m| MaterialDoc {
                    surface: m.words[0],
                    layers: Bits(m.words[1]),
                    words: m.words[2..].try_into().expect("six words"),
                })
            })
            .collect()
    });
    Ok(CollisionDoc { materials, bodies })
}

/// The document of an `hkx`; an error for what could not be written again.
pub fn read(data: &[u8]) -> Result<CollisionDoc> {
    let mut packfile = Packfile::parse(data)?;
    let physics = Physics::from_packfile(&packfile)?;
    physics.store(&mut packfile)?;
    if packfile.to_bytes() != data {
        return Err(wrong(
            "the packfile is laid out in a way that is not written back byte for byte",
        ));
    }
    document(&physics)
}

/// Checks numbers that make a size.
fn sizes(what: &str, values: &[f32]) -> Result<()> {
    if values.iter().all(|v| v.is_finite() && *v >= 0.0) {
        Ok(())
    } else {
        Err(wrong(format!("{what}: a number of 0 or more is expected")))
    }
}

/// `xyz` over a stored vector: its fourth number stays.
fn over(old: Option<[f32; 4]>, new: &Three) -> [f32; 4] {
    let [x, y, z] = floats(new);
    [x, y, z, old.map_or(0.0, |o| o[3])]
}

fn with_or_new(old: Option<&Shape>, kind: ShapeKind) -> Shape {
    match old {
        Some(old) => old.with(kind),
        None => kind.into(),
    }
}

/// The shape a document describes; `old` is what it is written over.
fn make_shape(doc: &ShapeDoc, old: Option<&Shape>, files: &dyn Files) -> Result<Shape> {
    if let Some(old) = old
        && shape_doc(old)? == *doc
    {
        return Ok(old.clone());
    }
    let whole = old;
    let old = old.map(|o| inner(o).0);
    let kind_of = |old: Option<&Shape>| old.map(|o| o.kind.clone());
    Ok(match doc {
        ShapeDoc::Sphere { radius } => {
            sizes("radius", &[radius.0])?;
            let old = old.filter(|o| matches!(o.kind, ShapeKind::Sphere { .. }));
            with_or_new(old, ShapeKind::Sphere { radius: radius.0 })
        }
        ShapeDoc::Box { size, margin } => {
            sizes("size", &floats(size))?;
            sizes("margin", &[margin.0])?;
            let old = old.filter(|o| matches!(o.kind, ShapeKind::Box { .. }));
            let stored = match kind_of(old) {
                Some(ShapeKind::Box { half_extents, .. }) => Some(half_extents),
                _ => None,
            };
            let kind = ShapeKind::Box {
                radius: margin.0,
                half_extents: over(stored, &size.map(|v| Real(v.0 * 0.5))),
            };
            with_or_new(old, kind)
        }
        ShapeDoc::Capsule { radius, from, to } => {
            sizes("radius", &[radius.0])?;
            let old = old.filter(|o| matches!(o.kind, ShapeKind::Capsule { .. }));
            let (a, b) = match kind_of(old) {
                Some(ShapeKind::Capsule { a, b, .. }) => (Some(a), Some(b)),
                // The game's capsules have the radius there too.
                _ => (Some([radius.0; 4]), Some([radius.0; 4])),
            };
            let kind = ShapeKind::Capsule {
                radius: radius.0,
                a: over(a, from),
                b: over(b, to),
            };
            with_or_new(old, kind)
        }
        ShapeDoc::Cylinder {
            radius,
            from,
            to,
            margin,
        } => {
            sizes("radius", &[radius.0, margin.0])?;
            let old = old.filter(|o| match &o.kind {
                // Another direction needs other perpendiculars: anew.
                ShapeKind::Cylinder { a, b, .. } => {
                    let along = |p: [f32; 3], q: [f32; 3]| {
                        let d = [0, 1, 2].map(|k| q[k] - p[k]);
                        let l = d.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-9);
                        d.map(|v| v / l)
                    };
                    let before = along([a[0], a[1], a[2]], [b[0], b[1], b[2]]);
                    let now = along(floats(from), floats(to));
                    (0..3).all(|k| (before[k] - now[k]).abs() < 1e-4)
                }
                _ => false,
            });
            let (a, b) = match kind_of(old) {
                Some(ShapeKind::Cylinder { a, b, .. }) => (Some(a), Some(b)),
                _ => (None, None),
            };
            let kind = ShapeKind::Cylinder {
                radius: margin.0,
                cylinder_radius: radius.0,
                a: over(a, from),
                b: over(b, to),
            };
            with_or_new(old, kind)
        }
        ShapeDoc::Convex { margin, points } => {
            sizes("margin", &[margin.0])?;
            let points: Vec<[f32; 3]> = points.iter().map(floats).collect();
            if points.iter().flatten().any(|v| !v.is_finite()) {
                return Err(wrong("points: a point is not a number"));
            }
            collision::hull_of(&points, margin.0)?
        }
        ShapeDoc::Moved {
            position,
            margin,
            shape,
        } => {
            let old = old.filter(|o| matches!(o.kind, ShapeKind::ConvexTranslate { .. }));
            let (stored, child) = match old.map(|o| &o.kind) {
                Some(ShapeKind::ConvexTranslate {
                    translation, child, ..
                }) => (Some(*translation), Some(&**child)),
                _ => (None, None),
            };
            let child = convex(make_shape(shape, child, files)?)?;
            let kind = ShapeKind::ConvexTranslate {
                radius: margin.map_or_else(|| margin_for(&child), |m| m.0),
                translation: over(stored, position),
                child: Box::new(child),
            };
            with_or_new(old, kind)
        }
        ShapeDoc::Turned {
            position,
            axes,
            degrees,
            margin,
            shape,
        } => {
            let old = old.filter(|o| matches!(o.kind, ShapeKind::ConvexTransform { .. }));
            let (stored, child) = match old.map(|o| &o.kind) {
                Some(ShapeKind::ConvexTransform {
                    transform, child, ..
                }) => (Some(*transform), Some(&**child)),
                _ => (None, None),
            };
            let child = convex(make_shape(shape, child, files)?)?;
            let axes = axes_of(axes.as_ref(), degrees.as_ref())?;
            let column = |k: usize, v: &Three| over(stored.map(|s| s[k]), v);
            let kind = ShapeKind::ConvexTransform {
                radius: margin.map_or_else(|| margin_for(&child), |m| m.0),
                transform: [
                    column(0, &reals(&axes[0])),
                    column(1, &reals(&axes[1])),
                    column(2, &reals(&axes[2])),
                    column(3, position),
                ],
                child: Box::new(child),
            };
            with_or_new(old, kind)
        }
        ShapeDoc::List { tree, shapes } => {
            let old = old.filter(|o| matches!(o.kind, ShapeKind::List { .. }));
            let (children, info): (&[Shape], &[[u8; 12]]) = match old.map(|o| &o.kind) {
                Some(ShapeKind::List {
                    children,
                    child_info,
                    ..
                }) => (children, child_info),
                _ => (&[], &[]),
            };
            if shapes.is_empty() {
                return Err(wrong("shapes: a list needs a shape"));
            }
            let mut made = Vec::with_capacity(shapes.len());
            for (i, doc) in shapes.iter().enumerate() {
                let shape = make_shape(doc, children.get(i), files)
                    .map_err(|e| wrong(format!("shapes/{i}: {e}")))?;
                let (lo, hi) = bounds(&shape)
                    .ok_or_else(|| wrong(format!("shapes/{i}: the shape has no size")))?;
                made.push((shape, lo, hi));
            }
            let (mut list, code) = collision::list_of(made);
            if let ShapeKind::List { child_info, .. } = &mut list {
                *child_info = info.to_vec();
                child_info.resize(shapes.len(), [0; 12]);
            }
            let list = with_or_new(old, list);
            under_tree(whole, *tree, list, code)
        }
        ShapeDoc::Mesh {
            tree,
            scale,
            offset,
            model,
            kind,
            ..
        } => {
            let old = old.filter(|o| {
                matches!(
                    o.kind,
                    ShapeKind::SimpleMesh { .. } | ShapeKind::ExtendedMesh(_)
                )
            });
            if !tree {
                return Err(wrong("a changed mesh always has its search tree"));
            }
            let kind = match (kind, model) {
                (Some(kind), Some(_)) => kind.parse()?,
                (None, _) => CollisionKind::Mesh,
                (Some(_), None) => {
                    return Err(wrong("kind: it says what is made of a `model`"));
                }
            };
            let mut mesh = match (model, old) {
                (Some(path), _) => files.model(path)?,
                (None, None) => {
                    return Err(wrong("a new mesh needs `model`, the file of its triangles"));
                }
                (None, Some(_)) if scale.is_none() && offset.is_none() => {
                    return Err(wrong(
                        "the numbers of a mesh only describe it; change it with `scale`, \
                         `offset` or `model`",
                    ));
                }
                (None, Some(old)) => {
                    let mesh = shape_mesh(old);
                    CollisionMesh {
                        positions: mesh.positions,
                        triangles: mesh.triangles,
                        pieces: Vec::new(),
                    }
                }
            };
            let scale = scale.as_ref().map_or([1.0; 3], floats);
            let offset = offset.as_ref().map_or([0.0; 3], floats);
            if scale.iter().any(|s| !s.is_finite() || *s <= 0.0) {
                return Err(wrong("scale: numbers above 0 are expected"));
            }
            for p in &mut mesh.positions {
                for a in 0..3 {
                    p[a] = p[a] * scale[a] + offset[a];
                }
            }
            let mut shape = collision::shape_of(&mesh, kind)?;
            keep_surfaces(&mut shape, old);
            shape
        }
    })
}

/// The surfaces of the triangles of a mesh whose triangles are the same.
fn keep_surfaces(shape: &mut Shape, old: Option<&Shape>) {
    let Some(ShapeKind::SimpleMesh {
        triangles: before,
        material_indices: surfaces,
        ..
    }) = old.map(|o| &o.kind)
    else {
        return;
    };
    if let ShapeKind::Mopp { child, .. } = &mut shape.kind
        && let ShapeKind::SimpleMesh {
            triangles,
            material_indices,
            ..
        } = &mut child.kind
        && triangles == before
    {
        material_indices.clone_from(surfaces);
    }
}

fn under_tree(old: Option<&Shape>, tree: bool, list: Shape, code: mopp::MoppCode) -> Shape {
    if !tree {
        return list;
    }
    let old = old.filter(|o| matches!(o.kind, ShapeKind::Mopp { .. }));
    let kind = ShapeKind::Mopp {
        code,
        child: Box::new(list),
    };
    with_or_new(old, kind)
}

fn margin_for(child: &Shape) -> f32 {
    match &child.kind {
        ShapeKind::Sphere { radius } | ShapeKind::Capsule { radius, .. } => *radius,
        _ => convex_radius(child),
    }
}

/// Only convex shapes are moved and turned on their own.
fn convex(shape: Shape) -> Result<Shape> {
    match shape.kind {
        ShapeKind::List { .. }
        | ShapeKind::Mopp { .. }
        | ShapeKind::SimpleMesh { .. }
        | ShapeKind::ExtendedMesh(_) => Err(wrong(
            "a list or a mesh is not moved as one shape; move the body, or its shapes",
        )),
        _ => Ok(shape),
    }
}

fn make_body(
    doc: &BodyDoc,
    old: Option<(&BodyDoc, &RigidBody)>,
    files: &dyn Files,
) -> Result<RigidBody> {
    let mut body = match old {
        Some((_, body)) => body.clone(),
        None => {
            let shape = make_shape(&doc.shape, None, files)?;
            let mut new = Physics::fixed(vec![(doc.name.clone(), shape)], Vec::new());
            let mut body = new.systems.remove(0).bodies.remove(0);
            if let Some(b) = bounds(&body.shape) {
                body.fit(None, b);
            }
            body
        }
    };
    body.name.clone_from(&doc.name);
    body.friction = doc.friction.0;
    body.restitution = doc.bounce.0;
    let motion = motion_text(body.motion_type);
    if doc.motion.as_ref().is_some_and(|m| *m != motion) {
        return Err(wrong(format!(
            "motion: the body is `{motion}`, and a body does not become another kind; copy one \
             that moves the way you need"
        )));
    }
    if doc.mass != shown_mass(&body)
        && let Some(mass) = doc.mass
    {
        body.set_mass(mass.0)?;
    }
    if doc.material != body_material(&body) {
        body.properties.retain(|p| p.key != PROPERTY_MATERIAL);
        if let Some(material) = doc.material {
            body.properties.push(Property {
                key: PROPERTY_MATERIAL,
                value: u64::from(material as u32),
                padding: 0,
            });
        }
    }
    if old.is_some_and(|(before, _)| before.shape != doc.shape) {
        let shape = make_shape(&doc.shape, Some(&body.shape), files)?;
        let now = bounds(&shape).ok_or_else(|| wrong("shape: it has no size"))?;
        let before = bounds(&body.shape);
        body.shape = shape;
        body.fit(before, now);
    }
    let placed = old.is_some_and(|(before, _)| {
        (before.position, before.axes, before.degrees) == (doc.position, doc.axes, doc.degrees)
    });
    if !placed {
        body.place(
            axes_of(doc.axes.as_ref(), doc.degrees.as_ref())?,
            floats(&doc.position),
        );
    }
    Ok(body)
}

impl CollisionDoc {
    /// The packfile this describes, written over the data it was made from.
    pub fn to_data(&self, base: &[u8], files: &dyn Files) -> Result<Vec<u8>> {
        let mut packfile = Packfile::parse(base)?;
        let mut physics = Physics::from_packfile(&packfile)?;
        let before = document(&physics)?;
        if before == *self {
            return Ok(base.to_vec());
        }
        let old: Vec<RigidBody> = physics.bodies().cloned().collect();
        let mut bodies: Vec<Vec<RigidBody>> = vec![Vec::new(); physics.systems.len()];
        for (n, doc) in self.bodies.iter().enumerate() {
            let at = |e: Error| wrong(format!("bodies/{n}: {}", plain(&e)));
            let from = match doc.id {
                None => None,
                Some(id) => Some((
                    before.bodies.get(id).ok_or_else(|| {
                        at(wrong(format!(
                            "id {id}: the file has {} bodies; leave the id out for a new one",
                            old.len()
                        )))
                    })?,
                    &old[id],
                )),
            };
            let body = make_body(doc, from, files).map_err(at)?;
            bodies
                .get_mut(doc.system)
                .ok_or_else(|| at(wrong(format!("no system {}", doc.system))))?
                .push(body);
        }
        let count = self.materials.as_ref().map_or(0, Vec::len);
        for (n, doc) in self.bodies.iter().enumerate() {
            let known = doc.id.and_then(|id| before.bodies.get(id));
            if let Some(material) = doc.material
                && known.is_none_or(|b| b.material != doc.material)
                && !(1..=count as i64).contains(&i64::from(material))
            {
                return Err(wrong(format!(
                    "bodies/{n}: material {material}: there are {count}, from 1"
                )));
            }
        }
        for (system, bodies) in physics.systems.iter_mut().zip(bodies) {
            system.bodies = bodies;
        }
        physics.materials = self.materials.as_ref().map(|list| {
            list.iter()
                .map(|m| {
                    m.as_ref().map(|m| {
                        let mut words = [m.surface, m.layers.0, 0, 0, 0, 0, 0, 0];
                        words[2..].copy_from_slice(&m.words);
                        EaMaterial { words }
                    })
                })
                .collect()
        });
        if physics.bodies().next().is_none() {
            return Err(wrong("bodies: collision needs a body"));
        }
        physics.store(&mut packfile)?;
        let data = packfile.to_bytes();
        Physics::parse(&data)?;
        Ok(data)
    }
}

/// The text of an error about an argument without the words before it.
fn plain(error: &Error) -> String {
    match error {
        Error::InvalidArgument(why) => why.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{NoFiles, Tree, TreeEdit, edit, to_text};
    use super::*;
    use crate::resource::hkx::TYPE_HKX;
    use crate::resource::hkx::collision::DEFAULT_MATERIAL;
    use crate::resource::hkx::geometry::physics_mesh;

    fn cube(low: f32, high: f32) -> CollisionMesh {
        let positions: Vec<[f32; 3]> = (0..8)
            .map(|i| [0, 1, 2].map(|a| if i >> a & 1 == 0 { low } else { high }))
            .collect();
        let triangles = [
            [0, 1, 3],
            [0, 3, 2],
            [4, 6, 7],
            [4, 7, 5],
            [0, 4, 5],
            [0, 5, 1],
            [2, 3, 7],
            [2, 7, 6],
            [0, 2, 6],
            [0, 6, 4],
            [1, 5, 7],
            [1, 7, 3],
        ];
        CollisionMesh {
            positions,
            triangles: triangles.to_vec(),
            pieces: Vec::new(),
        }
    }

    /// Files with one model, a cube of 2 m.
    struct Model;

    impl Files for Model {
        fn picture(&self, _: &str) -> Option<u32> {
            None
        }
        fn texture(&self, _: &str) -> Result<Option<u32>> {
            Ok(None)
        }
        fn model(&self, path: &str) -> Result<CollisionMesh> {
            assert_eq!(path, "cube.glb");
            Ok(cube(-1.0, 1.0))
        }
    }

    fn sample() -> Vec<u8> {
        let mesh = collision::mesh_shape(&cube(0.0, 1.0)).unwrap().0;
        let boxed = collision::box_shape(&cube(2.0, 4.0)).unwrap();
        let hull = collision::hull_shape(&cube(0.0, 1.0)).unwrap();
        let capsule = ShapeKind::Capsule {
            radius: 0.5,
            a: [0.0, 0.0, 0.0, 0.5],
            b: [0.0, 2.0, 0.0, 0.5],
        };
        let bodies = [mesh, boxed, hull, capsule.into()];
        let bodies = bodies.into_iter().map(|s| (Some("part".into()), s));
        Physics::fixed(bodies.collect(), vec![DEFAULT_MATERIAL])
            .to_bytes()
            .unwrap()
    }

    fn change(data: &[u8], edits: &[&str]) -> Result<Vec<u8>> {
        let edits: Vec<TreeEdit> = edits.iter().map(|e| TreeEdit::parse(e).unwrap()).collect();
        edit(TYPE_HKX, data, &edits, &Model)
    }

    #[test]
    fn collision_is_read_moved_and_resized() {
        let data = sample();
        let text = to_text(TYPE_HKX, &data).unwrap();
        let tree = Tree::parse(&text).unwrap();
        let word = |path: &str| tree.at(path).and_then(Tree::text).unwrap().to_owned();
        assert_eq!(word("bodies/0/shape/type"), "mesh");
        assert_eq!(word("bodies/1/shape/shape/type"), "box");
        assert_eq!(word("bodies/2/shape/type"), "convex");
        assert_eq!(word("bodies/3/shape/type"), "capsule");
        assert_eq!(word("bodies/3/motion"), "fixed");

        let new = change(
            &data,
            &[
                "bodies/0/shape/offset=[10, 0, 0]",
                "bodies/0/shape/scale=[2, 1, 1]",
                "bodies/1/shape/shape/size=[1, 2, 3]",
                "bodies/2/shape/points/0=[-1, -1, -1]",
                "bodies/3/position=[0, 5, 0]",
                "bodies/3/degrees=[0, 0, 90]",
                "bodies/3/friction=0.9",
                "materials/0/surface=7",
            ],
        )
        .unwrap();
        let physics = Physics::parse(&new).unwrap();
        let b: Vec<&RigidBody> = physics.bodies().collect();
        assert_eq!(
            bounds(&b[0].shape),
            Some(([10.0, 0.0, 0.0], [12.0, 1.0, 1.0]))
        );
        let ShapeKind::ConvexTranslate { child, .. } = &b[1].shape.kind else {
            panic!("{:?}", b[1].shape);
        };
        assert!(matches!(
            child.kind,
            ShapeKind::Box { half_extents, .. } if half_extents == [0.5, 1.0, 1.5, 0.0]
        ));
        let (low, _) = shape_mesh(&b[2].shape).bounds().unwrap();
        assert_eq!(low, [-1.0; 3]);
        // The capsule lies along x now, 5 m up.
        assert_eq!(b[3].translation, [0.0, 5.0, 0.0]);
        assert!((b[3].rotation[1][0] + 1.0).abs() < 1e-6);
        let (low, high) = physics_mesh(&physics).bounds().unwrap();
        assert!(
            (low[0] + 2.5).abs() < 0.01 && high[0] == 12.0,
            "{low:?} {high:?}"
        );
        assert_eq!(b[3].friction, 0.9);
        assert_eq!(physics.materials.as_ref().unwrap()[0].unwrap().words[0], 7);
        // What was written is a document again, and stays as it is.
        let again = to_text(TYPE_HKX, &new).unwrap();
        assert_eq!(
            super::super::from_text(TYPE_HKX, &again, Some(&new), &NoFiles).unwrap(),
            new
        );
    }

    #[test]
    fn bodies_are_added_copied_and_removed() {
        let data = sample();
        let new = change(
            &data,
            &[
                r#"bodies/-={"name": "new", "material": 1, "friction": 0.5, "bounce": 0, "position": [0, 0, 0], "shape": {"type": "list", "shapes": [{"type": "sphere", "radius": 1}, {"type": "moved", "position": [3, 0, 0], "shape": {"type": "box", "size": [1, 1, 1], "margin": 0.05}}]}}"#,
                r#"bodies/-={"id": 3, "material": 1, "friction": 0.5, "bounce": 0.4, "position": [0, 0, 9], "shape": {"type": "sphere", "radius": 2}}"#,
                r#"bodies/0/shape={"type": "mesh", "model": "cube.glb"}"#,
                r#"bodies/1/shape={"type": "mesh", "model": "cube.glb", "kind": "hull", "offset": [0, 1, 0]}"#,
            ],
        )
        .unwrap();
        let physics = Physics::parse(&new).unwrap();
        let b: Vec<&RigidBody> = physics.bodies().collect();
        assert_eq!(b.len(), 6);
        assert!(matches!(b[0].shape.kind, ShapeKind::Mopp { .. }));
        assert_eq!(bounds(&b[0].shape), Some(([-1.0; 3], [1.0; 3])));
        assert!(matches!(b[1].shape.kind, ShapeKind::ConvexVertices { .. }));
        let ShapeKind::Mopp { code, child } = &b[4].shape.kind else {
            panic!("{:?}", b[4].shape);
        };
        assert_eq!(code.query([0.0; 3], [0.1; 3]).unwrap(), [0]);
        assert!(matches!(&child.kind, ShapeKind::List { children, .. } if children.len() == 2));
        assert!(
            (b[4].object_radius - 3.7).abs() < 0.8,
            "{}",
            b[4].object_radius
        );
        assert!(matches!(b[5].shape.kind, ShapeKind::Sphere { radius: 2.0 }));

        let mut tree = Tree::parse(&to_text(TYPE_HKX, &new).unwrap()).unwrap();
        for _ in 0..5 {
            tree.edit(&TreeEdit::remove("bodies/0")).unwrap();
        }
        let one =
            super::super::from_text(TYPE_HKX, tree.to_text().as_bytes(), Some(&new), &NoFiles);
        assert_eq!(Physics::parse(&one.unwrap()).unwrap().bodies().count(), 1);
        for wrong in [
            "bodies/0/material=2",
            "bodies/0/motion=box",
            "bodies/0/mass=5",
            "bodies/0/id=9",
            "bodies/0/shape/triangles=1",
            "bodies/1/shape/shape/size=[-1, 1, 1]",
            "bodies/1/axes=[[1, 0, 0], [1, 0, 0], [0, 0, 1]]",
            "bodies=[]",
            "bodies/0/shape/kind=hull",
            "bodies/0/shape/type=torus",
        ] {
            assert!(change(&data, &[wrong]).is_err(), "{wrong}");
        }
    }
}
