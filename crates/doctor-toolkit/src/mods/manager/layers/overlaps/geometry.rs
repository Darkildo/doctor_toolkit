//! Geometry comes from the same expanded parts, state and placement rules
//! as the level view. A reference in an unused state is not a collider.
use super::{Bounds, Layers, Matrix, Models, Point, TYPE_MESH, TYPE_MESH_VOLATILE, TYPE_METAMODEL};
use crate::{
    Result,
    level::{LodRange, model},
    resource::{mesh::Model, metamodel::MetaModel},
    workspace::ResourceKey,
};
#[cfg(feature = "walk")]
use crate::{
    level::walk::physics::{Affine, Parts, physics_parts},
    resource::hkx::{TYPE_HKX, physics::Physics},
};
use std::sync::Arc;

struct Resolver<'a> {
    models: &'a Models,
    layers: &'a Layers,
    stream: &'a str,
    error: Option<crate::Error>,
}

impl model::MetaModels for Resolver<'_> {
    fn metamodel(&mut self, id: u32) -> Option<Arc<MetaModel>> {
        let key = self.models.find(self.stream, TYPE_METAMODEL, id)?;
        match self.layers.read(key) {
            Ok(resolved) => MetaModel::parse(&resolved.data?).ok().map(Arc::new),
            Err(err) => {
                self.error = Some(err);
                None
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Geometry {
    pieces: Vec<(Bounds, Matrix, Option<LodRange>)>,
    incomplete: bool,
    #[cfg(feature = "walk")]
    bodies: Vec<(Matrix, Physics, Parts)>,
}

impl Models {
    pub(super) fn geometry(&self, layers: &Layers, stream: &str, id: u32) -> Result<Geometry> {
        let Some(key) = self.find(stream, TYPE_METAMODEL, id) else {
            return Ok(Geometry::default());
        };
        let mut resolver = Resolver {
            models: self,
            layers,
            stream: &key.stream,
            error: None,
        };
        let desc = model::expand(id, &mut resolver);
        if let Some(error) = resolver.error {
            return Err(error);
        }
        let mut geometry = Geometry {
            incomplete: !desc.missing.is_empty() || !desc.trees.is_empty(),
            ..Default::default()
        };
        for part in desc.pieces {
            if let Some(b) = self.mesh_bounds(layers, &key.stream, part.mesh)? {
                geometry.pieces.push((b, part.matrix, part.lod));
            } else {
                geometry.incomplete = true;
            }
        }
        #[cfg(feature = "walk")]
        for marker in desc.collisions {
            if let Some(hkx) = self.find(&key.stream, TYPE_HKX, marker.resource)
                && let Some(data) = layers.read(hkx)?.data
                && let Ok(body) = Physics::parse(&data)
            {
                let parts = physics_parts(&body, &Affine::IDENTITY);
                geometry.bodies.push((marker.matrix, body, parts));
            }
        }
        Ok(geometry)
    }

    fn mesh_bounds(&self, layers: &Layers, stream: &str, id: u32) -> Result<Option<Bounds>> {
        let Some(mesh) = self.find(stream, TYPE_MESH, id) else {
            return Ok(None);
        };
        let Some(data) = layers.read(mesh)?.data else {
            return Ok(None);
        };
        let other = ResourceKey {
            stream: mesh.stream.clone(),
            type_id: TYPE_MESH_VOLATILE,
            ids: mesh.ids.map(|n| !n),
        };
        let volatile = layers.read(&other)?.data.unwrap_or_default();
        let Ok(model) = Model::parse(&data, &volatile) else {
            return Ok(None);
        };
        let bounds = Bounds {
            min: model.aabb_min,
            max: model.aabb_max,
        };
        Ok(bounds.valid().then_some(bounds))
    }
}

#[derive(Default)]
pub(super) struct Placed {
    pub bounds: Option<Bounds>,
    ranges: Vec<(Point, LodRange)>,
    #[cfg(feature = "walk")]
    parts: Parts,
}

impl Bounds {
    fn valid(self) -> bool {
        (0..3).all(|i| {
            self.min[i].is_finite() && self.max[i].is_finite() && self.min[i] <= self.max[i]
        })
    }
}

impl Geometry {
    pub(super) fn place(&self, matrix: Matrix) -> Placed {
        let mut out = Placed::default();
        let mut all_ranges = !self.incomplete;
        for &(bounds, local, lod) in &self.pieces {
            let at = model::compose(&local, &matrix);
            out.include(bounds.world(at));
            // Distance is measured from each transformed part's origin.
            if let Some(range) = lod
                && range[0] >= 0.
                && range[0] < range[1]
            {
                out.ranges.push((std::array::from_fn(|i| at[3][i]), range));
            } else {
                all_ranges = false;
            }
        }
        if !all_ranges {
            out.ranges.clear();
        }
        #[cfg(feature = "walk")]
        {
            for (local, body, parts) in &self.bodies {
                let matrix = model::compose(local, &matrix);
                if !matrix.iter().flatten().all(|n| n.is_finite()) {
                    continue;
                }
                let at = Affine::from_rows(&matrix);
                if let Some(pose) = at.rigid() {
                    out.parts
                        .extend(parts.iter().map(|(p, s)| (pose * *p, s.clone())));
                } else {
                    out.parts.extend(physics_parts(body, &at));
                }
            }
            for i in 0..out.parts.len() {
                let (p, s) = &out.parts[i];
                let b = s.compute_aabb(p);
                out.include(Bounds {
                    min: b.mins.to_array(),
                    max: b.maxs.to_array(),
                });
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Collision {
    /// At least one pair of interpreted HKX shapes has positive penetration.
    Penetrating,
    /// Supported shapes tested, no penetration found. This includes touching.
    Clear,
    /// At least one shape pair could not be tested.
    Unsupported,
    /// One or both objects have no readable, placed shapes.
    Unavailable,
}

impl Placed {
    fn include(&mut self, b: Bounds) {
        if !b.valid() {
            return;
        }
        let v = self.bounds.get_or_insert(b);
        for i in 0..3 {
            v.min[i] = v.min[i].min(b.min[i]);
            v.max[i] = v.max[i].max(b.max[i]);
        }
    }

    /// The two *visual* LOD intervals cannot be active for one eye if
    /// either near bound exceeds the other far bound plus origin separation.
    /// This says nothing about simulation, missions or gameplay triggers.
    pub(super) fn separate_lods(&self, other: &Self) -> bool {
        !self.ranges.is_empty()
            && !other.ranges.is_empty()
            && self.ranges.iter().all(|(p, a)| {
                other.ranges.iter().all(|(q, b)| {
                    let d = (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>().sqrt();
                    a[0] > b[1] + d || b[0] > a[1] + d
                })
            })
    }

    #[cfg(feature = "walk")]
    pub(super) fn test(&self, other: &Self) -> Collision {
        if self.parts.is_empty() || other.parts.is_empty() {
            return Collision::Unavailable;
        }
        let mut result = Collision::Clear;
        for (pose_a, a) in &self.parts {
            for (pose_b, b) in &other.parts {
                match rapier3d::parry::query::contact(pose_a, a.as_ref(), pose_b, b.as_ref(), 0.) {
                    Ok(Some(contact)) if contact.dist < -0.0001 => return Collision::Penetrating,
                    Err(_) => result = Collision::Unsupported,
                    _ => {}
                }
            }
        }
        result
    }
    #[cfg(not(feature = "walk"))]
    pub(super) fn test(&self, _other: &Self) -> Collision {
        Collision::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::IDENTITY;

    #[test]
    fn exclusive_visual_lods_require_known_ranges_and_close_part_origins() {
        let geometry = |range| Geometry {
            pieces: vec![(
                Bounds {
                    min: [-10.; 3],
                    max: [10.; 3],
                },
                IDENTITY,
                range,
            )],
            ..Default::default()
        };
        let near = geometry(Some([0., 10.])).place(IDENTITY);
        let far = geometry(Some([12., 100.]));
        let mut moved = IDENTITY;
        moved[3][0] = 3.;
        assert!(near.separate_lods(&far.place(IDENTITY)));
        assert!(!near.separate_lods(&far.place(moved)));
        assert!(!near.separate_lods(&geometry(None).place(IDENTITY)));
    }

    #[cfg(feature = "walk")]
    #[test]
    fn rotated_boxes_can_overlap_in_bounds_without_penetrating() {
        use crate::resource::hkx::physics::ShapeKind;
        let shape = ShapeKind::Box {
            radius: 0.,
            half_extents: [2., 0.5, 0.2, 0.],
        };
        let body = Physics::fixed(vec![(None, shape.into())], Vec::new());
        let parts = physics_parts(&body, &Affine::IDENTITY);
        let geom = Geometry {
            bodies: vec![(IDENTITY, body, parts)],
            ..Default::default()
        };
        let c = std::f32::consts::FRAC_1_SQRT_2;
        let at = |dy, z| {
            geom.place([
                [c, 0., c, 0.],
                [0., 1., 0., 0.],
                [-c, 0., c, 0.],
                [0., dy, z, 1.],
            ])
        };
        let a = at(0., 0.);
        let b = at(0., 1.);
        assert!(a.bounds.unwrap().overlaps(b.bounds.unwrap()));
        assert_eq!(a.test(&b), Collision::Clear);
        assert_eq!(a.test(&at(0., 0.1)), Collision::Penetrating);
        assert_eq!(a.test(&at(1., 0.)), Collision::Clear);
        assert!(!a.bounds.unwrap().overlaps(at(3., 0.).bounds.unwrap()));
        assert_eq!(a.test(&Placed::default()), Collision::Unavailable);
    }
}
