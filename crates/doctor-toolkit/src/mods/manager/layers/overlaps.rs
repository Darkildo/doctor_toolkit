//! Advisory world-space overlap checks. These are bounds of the static
//! model meshes, not a physics simulation. Only placements added or moved
//! by different active layers are compared. No changes are recorded.
use super::{Layers, Origin};
use crate::{
    Error, Result,
    resource::{
        delta,
        logic::{TYPE_METAMODEL, TYPE_SIMGROUP},
        mesh::{Model, TYPE_MESH, TYPE_MESH_VOLATILE},
        metamodel,
        simgroup::{Guid, SimGroup},
    },
    work,
    workspace::ResourceKey,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const LIMIT: usize = 500;
type Matrix = [[f32; 4]; 4];
type Point = [f32; 3];

#[derive(Debug, Clone)]
pub struct Object {
    pub origin: Origin,
    pub key: ResourceKey,
    pub guid: Guid,
    pub name: String,
    pub position: Point,
    pub model: u32,
}

#[derive(Debug)]
pub struct Warning {
    pub first: Object,
    pub second: Object,
    /// When a model was missing or ambiguous only coincident anchors
    /// (within 10 cm) are reported.
    pub anchors: bool,
}

#[derive(Debug, Default)]
pub struct Report {
    pub objects: usize,
    pub without_bounds: usize,
    pub unreadable_streams: usize,
    pub warnings: Vec<Warning>,
    pub truncated: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct Pose {
    model: u32,
    matrix: Matrix,
}

fn poses(data: &[u8]) -> Result<HashMap<Guid, (Pose, String)>> {
    let group = SimGroup::parse(data)?;
    let mut placed = HashMap::new();
    for (index, obj) in group.objects.iter().enumerate() {
        if let (Some(model), Ok(matrix)) = (group.model(obj), group.placement(index))
            && matrix.iter().flatten().all(|n| n.is_finite())
        {
            let name = group.object_name(obj).unwrap_or_default().to_owned();
            if placed
                .insert(obj.guid, (Pose { model, matrix }, name))
                .is_some()
            {
                return Err(Error::mod_error(format!(
                    "duplicate object GUID {}",
                    obj.guid
                )));
            }
        }
    }
    Ok(placed)
}

impl Layers {
    /// Compare active placements only. Replaying contributing deltas
    /// attributes each object to the layer that last moved or replaced it.
    fn moved(&self, key: &ResourceKey, out: &mut Vec<(Object, Matrix)>) -> Result<()> {
        let row = self.read(key)?;
        let Some(final_data) = row.data else {
            return Ok(());
        };
        let base = self.base(key)?.data;
        let original = base.as_deref().map(poses).transpose()?.unwrap_or_default();
        let mut owners = HashMap::new();
        if let Some(manager) = &self.manager
            && let Some(chain) = self.plan.folded.get(key)
            && chain.len() > 1
            && row.contributors.len() > 1
        {
            let mut data = base.unwrap_or_default();
            let mut prior = original.clone();
            for &i in chain {
                work::check()?;
                let item = &manager.mods[i];
                let change = item
                    .manifest
                    .resources
                    .iter()
                    .find(|r| r.key == *key)
                    .ok_or_else(|| Error::mod_error(format!("missing placement {key}")))?;
                let payload = item.resource_store(&change.payload).get(&change.payload)?;
                data = if change.is_delta() {
                    delta::apply_resource(TYPE_SIMGROUP, &payload, &data)?.data
                } else {
                    payload
                };
                let current = poses(&data)?;
                for (id, (pose, _)) in &current {
                    if prior.get(id).is_none_or(|(old, _)| old != pose) {
                        owners.insert(
                            *id,
                            if self.project.as_ref() == Some(&item.id) {
                                Origin::Project(item.id.clone())
                            } else {
                                Origin::Mod(item.id.clone())
                            },
                        );
                    }
                }
                prior = current;
            }
            if data != final_data {
                return Err(Error::mod_error(format!("placement layers changed: {key}")));
            }
        }
        for (guid, (pose, name)) in poses(&final_data)? {
            if original.get(&guid).is_some_and(|(old, _)| *old == pose) {
                continue;
            }
            out.push((
                Object {
                    origin: owners.remove(&guid).unwrap_or_else(|| row.origin.clone()),
                    key: key.clone(),
                    guid,
                    name,
                    model: pose.model,
                    position: std::array::from_fn(|i| pose.matrix[3][i]),
                },
                pose.matrix,
            ));
        }
        Ok(())
    }

    /// Check all edited SimGroups, including objects in different streams.
    /// Run explicitly on a worker, as this can require a resource index.
    pub fn world_overlaps(&self) -> Result<Report> {
        let keys = self
            .plan
            .changes
            .keys()
            .chain(self.plan.rejected.keys())
            .chain(self.direct.iter().flat_map(|d| d.edits.keys()))
            .filter(|k| k.type_id == TYPE_SIMGROUP)
            .collect::<BTreeSet<_>>();
        let mut objects = Vec::new();
        for key in keys {
            work::check()?;
            self.moved(key, &mut objects)?;
        }
        let mut result = Report {
            objects: objects.len(),
            ..Default::default()
        };
        if objects.iter().all(|(o, _)| o.origin == objects[0].0.origin) {
            return Ok(result);
        }
        let (models, errors) = Models::new(self);
        result.unreadable_streams = errors;
        let mut cache = HashMap::new();
        let mut boxes = Vec::with_capacity(objects.len());
        for (object, transform) in objects {
            work::check()?;
            let shape = match cache.entry((object.key.stream.clone(), object.model)) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    *e.insert(models.bounds(self, &object.key.stream, object.model)?)
                }
            };
            let bounds = shape.map(|b| b.world(transform));
            result.without_bounds += usize::from(bounds.is_none());
            boxes.push((object, bounds));
        }
        compare(&mut boxes, &mut result)?;
        Ok(result)
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    min: Point,
    max: Point,
}

impl Bounds {
    fn world(self, m: Matrix) -> Self {
        // Row-major basis with Y up. Use interval arithmetic to account
        // for rotation, non-uniform scale and mirrored transforms.
        let mut out = Self {
            min: [0.; 3],
            max: [0.; 3],
        };
        for axis in 0..3 {
            out.min[axis] = m[3][axis];
            out.max[axis] = m[3][axis];
            for (i, basis) in m.iter().take(3).enumerate() {
                let a = self.min[i] * basis[axis];
                let b = self.max[i] * basis[axis];
                out.min[axis] += a.min(b);
                out.max[axis] += a.max(b);
            }
        }
        out
    }

    fn overlaps(self, other: Self) -> bool {
        (0..3)
            .all(|axis| self.min[axis].max(other.min[axis]) <= self.max[axis].min(other.max[axis]))
    }
}

struct Models(BTreeMap<(u32, u32), BTreeSet<ResourceKey>>);

impl Models {
    fn new(layers: &Layers) -> (Self, usize) {
        let game = &layers.game;
        work::stage(work::Stage::Reading, game.streams().len());
        let task = work::current();
        let (index, errors) = game.build_index(|_| {
            if let Some(w) = &task {
                w.advance();
            }
        });
        let mut models = Self(Default::default());
        let relevant = |kind| matches!(kind, TYPE_METAMODEL | TYPE_MESH);
        let mut add = |k: ResourceKey| {
            models
                .0
                .entry((k.type_id, k.name_id()))
                .or_default()
                .insert(k);
        };
        for entry in index.entries {
            if relevant(entry.header.type_id) {
                add(ResourceKey::new(
                    &game.streams()[entry.stream as usize].stream_name(),
                    &entry.header,
                ));
            }
        }
        for key in layers
            .plan
            .changes
            .keys()
            .chain(layers.direct.iter().flat_map(|d| d.edits.keys()))
        {
            if relevant(key.type_id) {
                add(key.clone());
            }
        }
        (models, errors.len())
    }

    fn find(&self, stream: &str, kind: u32, id: u32) -> Option<&ResourceKey> {
        let keys = self.0.get(&(kind, id))?;
        let mut local = keys.iter().filter(|k| k.stream == stream);
        let best = local
            .next()
            .or_else(|| if keys.len() == 1 { keys.first() } else { None })?;
        local.next().is_none().then_some(best)
    }

    fn bounds(&self, layers: &Layers, stream: &str, id: u32) -> Result<Option<Bounds>> {
        let Some(key) = self.find(stream, TYPE_METAMODEL, id) else {
            return Ok(None);
        };
        let Some(data) = layers.read(key)?.data else {
            return Ok(None);
        };
        let Ok(refs) = metamodel::resource_refs(&data) else {
            return Ok(None);
        };
        let mut bounds = Bounds {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        };
        for r in refs.into_iter().filter(|r| r.type_id.0 == TYPE_MESH) {
            let Some(mesh) = self.find(&key.stream, TYPE_MESH, r.target_id()) else {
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
            for i in 0..3 {
                bounds.min[i] = bounds.min[i].min(model.aabb_min[i]);
                bounds.max[i] = bounds.max[i].max(model.aabb_max[i]);
            }
        }
        Ok((0..3)
            .all(|i| {
                bounds.min[i].is_finite()
                    && bounds.max[i].is_finite()
                    && bounds.min[i] <= bounds.max[i]
            })
            .then_some(bounds))
    }
}

fn compare(boxes: &mut [(Object, Option<Bounds>)], report: &mut Report) -> Result<()> {
    // Include each anchor in the sweep interval for the fallback test.
    let start = |(item, b): &(Object, Option<Bounds>)| {
        b.map_or(item.position[0], |b| b.min[0].min(item.position[0]))
    };
    boxes.sort_by(|a, b| {
        start(a)
            .total_cmp(&start(b))
            .then_with(|| a.0.key.cmp(&b.0.key))
            .then_with(|| a.0.guid.0.cmp(&b.0.guid.0))
    });
    for (i, (a, first)) in boxes.iter().enumerate() {
        work::check()?;
        let end = first.map_or(a.position[0], |b| b.max[0].max(a.position[0]));
        for pair in &boxes[i + 1..] {
            if start(pair) > end + 0.1 {
                break;
            }
            let (b, second) = pair;
            if a.origin == b.origin {
                continue;
            }
            let anchors = match (first, second) {
                (Some(left), Some(right)) if left.overlaps(*right) => false,
                (Some(_), Some(_)) => continue,
                _ if (0..3)
                    .map(|k| (a.position[k] - b.position[k]).powi(2))
                    .sum::<f32>()
                    <= 0.01 =>
                {
                    true
                }
                _ => continue,
            };
            if report.warnings.len() == LIMIT {
                report.truncated = true;
                return Ok(());
            }
            report.warnings.push(Warning {
                first: a.clone(),
                second: b.clone(),
                anchors,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::GameInstance,
        mods::{
            ModManager,
            fold::tests::{edit_group, info, town, workspace},
        },
        testing::{YARD, YARD_SIMGROUP},
    };

    #[test]
    fn separate_streams_and_a_merged_group_detect_only_cross_mod_world_overlaps() -> Result<()> {
        let (dir, _) = town();
        let other = "gf2/town/second";
        std::fs::copy(
            dir.path().join(format!("{YARD}.str")),
            dir.path().join(format!("{other}.str")),
        )
        .unwrap();
        let game = GameInstance::open(dir.path())?;
        let root = tempfile::tempdir().unwrap();
        let mut mods = ModManager::open(&game)?;
        for (stream, id, obj, y) in [
            (YARD, "first", 0, 1.),
            (other, "second", 1, 1.),
            (YARD, "upstairs", 2, 9.),
            (YARD, "third", 3, 1.),
        ] {
            let ws = workspace(
                &game,
                &root.path().join(id),
                stream,
                YARD_SIMGROUP,
                |data| {
                    edit_group(data, |group| {
                        group.set_position(obj, [1., y, 3.]).unwrap();
                    })
                },
            );
            mods.install_workspace(&game, &ws, &info(id, "1.0"), None)?;
            assert!(mods.get(id).unwrap().manifest.resources[0].is_delta());
        }
        let view = Layers::open(&game, None, None)?;
        let report = view.world_overlaps()?;
        assert_eq!(report.objects, 4);
        assert_eq!(report.without_bounds, 0);
        assert_eq!(report.warnings.len(), 3);
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.first.key.stream != w.second.key.stream)
        );
        for w in &report.warnings {
            assert_ne!(w.first.origin, w.second.origin);
            assert!(!w.anchors);
            for item in [&w.first, &w.second] {
                assert_ne!(item.origin, Origin::Mod("upstairs".into()));
                assert_eq!(item.position, [1., 1., 3.]);
            }
        }
        let separated = Layers::with_mods(&game, None, None, &["first".into(), "upstairs".into()])?;
        assert!(separated.world_overlaps()?.warnings.is_empty());
        Ok(())
    }

    #[test]
    fn world_bounds_rotate_and_scale_and_do_not_mix_floors() {
        let model = Bounds {
            min: [0., 0., 0.],
            max: [1., 2., 3.],
        };
        let m = [
            [0., 0., 2., 0.],
            [0., 1., 0., 0.],
            [-1., 0., 0., 0.],
            [1., 2., 3., 1.],
        ];
        let world = model.world(m);
        assert_eq!(world.min, [-2., 2., 3.]);
        assert_eq!(world.max, [1., 4., 5.]);
        let mut higher = m;
        higher[3][1] = 5.;
        assert!(!world.overlaps(model.world(higher)));
    }
}
