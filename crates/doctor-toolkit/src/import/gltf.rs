//! Reading glTF 2.0 (`.gltf` with external or embedded buffers, `.glb`)
//! into a [`Scene`].
//!
//! Coordinates are taken as they are: the game uses Y up and the same
//! handedness and units as glTF, and the exporter
//! ([`crate::export::gltf`]) writes positions without a transform. Node
//! transforms of unskinned meshes are applied; skinned meshes are in bind
//! space, where glTF ignores the node transform.
//!
//! Every triangle primitive becomes one [`ScenePart`]; strips and fans are
//! turned into lists, points and lines are skipped with a warning. Joints
//! are the nodes of all skins (merged by name; without skins, every node
//! without a mesh), animations are sampled at the game's 29.97 frames per
//! second ([`SAMPLE_RATE`]).

use std::collections::HashMap;
use std::path::Path;

use super::gltf_data::{Accessors, GltfData, load_uri};
use super::objects::{MARK, tag_of};
use crate::resource::mesh_build::{PartGeometry, PartMorph};
use crate::resource::rcb::{Mat4, multiply};
use crate::scene::anim::{Keys, sample_keys};
use crate::scene::math::{self, IDENTITY};
use crate::scene::{
    JointTrack, Scene, SceneClip, SceneImage, SceneJoint, SceneMaterial, ScenePart, top_four,
    weights,
};
use crate::{Error, Result};

/// An image of a material (see [`SceneImage`]).
pub type GltfImage = SceneImage;
/// A material (see [`SceneMaterial`]).
pub type GltfMaterial = SceneMaterial;
/// One triangle primitive (see [`ScenePart`]).
pub type GltfPart = ScenePart;
/// A joint (see [`SceneJoint`]).
pub type GltfJoint = SceneJoint;
/// A glTF file read into a scene (see [`Scene`]).
pub type GltfModel = Scene;

/// Frame rate animations are sampled at (glTF has times, not frames): the
/// game's, so that clips exported by this toolkit come back key for key.
pub const SAMPLE_RATE: f32 = crate::resource::anim::FRAME_RATE;

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// Reads a `.glb` or `.gltf` file. External buffers and images are looked up
/// next to it.
pub fn read_file(path: &Path) -> Result<Scene> {
    let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
    read(&bytes, path.parent())
}

/// Reads glTF from memory; `base` resolves relative URIs (none: only
/// embedded data is allowed).
pub fn read(bytes: &[u8], base: Option<&Path>) -> Result<Scene> {
    let data = GltfData::open(bytes, base)?;
    let document = &data.document;
    let accessors = data.accessors();

    let mut model = Scene {
        warnings: data.warnings.clone(),
        ..Default::default()
    };
    // Images, then materials.
    let mut images: HashMap<usize, GltfImage> = HashMap::new();
    let mut image = |texture: gltf::Texture<'_>, model: &mut Scene| -> Option<GltfImage> {
        let source = texture.source();
        if let Some(found) = images.get(&source.index()) {
            return Some(found.clone());
        }
        let name = source
            .name()
            .map_or_else(|| format!("image{}", source.index()), str::to_owned);
        // `Image::source` of the gltf crate panics on an image that has a
        // buffer view and no MIME type, or neither a view nor a URI.
        let json = document.as_json().images.get(source.index())?;
        let mime = json.mime_type.as_ref().map(|m| m.0.clone());
        let loaded = match (&json.buffer_view, &json.uri, mime) {
            (Some(view), _, Some(mime)) => data
                .view(view.value())
                .map(|b| (b.into(), mime))
                .map_err(|e| invalid(format!("image `{name}`: {e}"))),
            (None, Some(uri), mime) => load_uri(uri, base)
                .map(|b| (b.into(), mime.unwrap_or_default()))
                .map_err(|e| invalid(format!("image `{name}`: {e}"))),
            _ => Err(invalid(format!(
                "image `{name}`: needs a URI, or a buffer view with a MIME type"
            ))),
        };
        match loaded {
            Ok((bytes, mime_type)) => {
                let img = GltfImage {
                    name,
                    mime_type,
                    bytes,
                };
                images.insert(source.index(), img.clone());
                Some(img)
            }
            Err(e) => {
                model.warnings.push(e.to_string());
                None
            }
        }
    };
    let mut base_uv: Vec<UvSource> = Vec::new();
    for material in document.materials() {
        let pbr = material.pbr_metallic_roughness();
        let base_color = pbr
            .base_color_texture()
            .and_then(|t| image(t.texture(), &mut model));
        let normal = material
            .normal_texture()
            .and_then(|t| image(t.texture(), &mut model));
        let roughness_metal = pbr
            .metallic_roughness_texture()
            .and_then(|t| image(t.texture(), &mut model));
        let emissive = material
            .emissive_texture()
            .and_then(|t| image(t.texture(), &mut model));
        let raw = material
            .index()
            .and_then(|i| data.raw.get("materials")?.get(i));
        let described = raw
            .and_then(|m| m.get("pbrMetallicRoughness"))
            .is_some_and(|pbr| {
                [
                    "roughnessFactor",
                    "metallicFactor",
                    "metallicRoughnessTexture",
                ]
                .iter()
                .any(|k| pbr.get(k).is_some())
            });
        let uv =
            UvSource::of(raw.and_then(|m| m.get("pbrMetallicRoughness")?.get("baseColorTexture")));
        let normal_uv = UvSource::of(raw.and_then(|m| m.get("normalTexture")));
        if base_color.is_some() && normal.is_some() && uv != normal_uv {
            model.warnings.push(format!(
                "material `{}`: the normal map has other texture coordinates than the colour; \
                 the game has one set for both, the colour's is used",
                material.name().unwrap_or("")
            ));
        }
        base_uv.push(if base_color.is_none() && normal.is_some() {
            normal_uv
        } else {
            uv
        });
        model.materials.push(GltfMaterial {
            name: material.name().map_or_else(
                || format!("material{}", model.materials.len()),
                str::to_owned,
            ),
            base_color,
            normal,
            specular: None,
            base_color_factor: pbr.base_color_factor(),
            alpha: material.alpha_mode() != gltf::material::AlphaMode::Opaque,
            blend: material.alpha_mode() == gltf::material::AlphaMode::Blend,
            roughness_metal,
            // Both are 1 for a file that says nothing.
            roughness: described.then(|| pbr.roughness_factor()),
            metal: described.then(|| pbr.metallic_factor()),
            emissive,
            emissive_factor: material.emissive_factor(),
            unused: material
                .occlusion_texture()
                .map(|_| "occlusion".to_owned())
                .into_iter()
                .collect(),
        });
    }

    // Node hierarchy: parents and world matrices of every node.
    let node_count = document.nodes().len();
    let parent_of = data.parents()?;
    let locals: Vec<Mat4> = document
        .nodes()
        .map(|n| flatten(n.transform().matrix()))
        .collect();
    let mut worlds: Vec<Option<Mat4>> = vec![None; node_count];
    for i in 0..node_count {
        world_of(i, &parent_of, &locals, &mut worlds, 0);
    }
    let world = |i: usize| worlds[i].unwrap_or(IDENTITY);
    // What an object is for ([`super::objects`]) stands in the name of its
    // node or of a node above it; the name of the mesh data says nothing: a
    // copy of an object shares it.
    let names: Vec<Option<String>> = document
        .nodes()
        .map(|n| n.name().map(str::to_owned))
        .collect();
    let object_name = |node: &gltf::Node<'_>, mesh: &gltf::Mesh<'_>| -> String {
        if let Some(name) = node.name()
            && tag_of(name).is_some()
        {
            return name.to_owned();
        }
        let mut above = parent_of[node.index()];
        while let Some(i) = above {
            if let Some(tag) = names[i].as_deref().and_then(tag_of) {
                return format!("{}{MARK}{tag}", node.name().unwrap_or("part"));
            }
            above = parent_of[i];
        }
        match (mesh.name(), node.name()) {
            (Some(mesh), Some(node)) if tag_of(mesh).is_some() => node.to_owned(),
            (mesh, node) => mesh.or(node).unwrap_or("part").to_owned(),
        }
    };

    // Walk the default scene (or every root node), depth first, in file order.
    let roots: Vec<gltf::Node<'_>> = match document
        .default_scene()
        .or_else(|| document.scenes().next())
    {
        Some(scene) => scene.nodes().collect(),
        None => document
            .nodes()
            .filter(|n| parent_of[n.index()].is_none())
            .collect(),
    };
    let mut order: Vec<gltf::Node<'_>> = Vec::new();
    let mut seen = vec![false; node_count];
    let mut stack: Vec<gltf::Node<'_>> = roots.into_iter().rev().collect();
    while let Some(node) = stack.pop() {
        if std::mem::replace(&mut seen[node.index()], true) {
            continue;
        }
        let children: Vec<_> = node.children().collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
        order.push(node);
    }

    // Joints: the nodes of all skins by name, with their parents.
    let mut joint_index: HashMap<String, usize> = HashMap::new();
    let mut joint_node: Vec<usize> = Vec::new();
    let mut joint_names: HashMap<usize, String> = HashMap::new();
    let node_name = |n: &gltf::Node<'_>| {
        n.name()
            .map_or_else(|| format!("joint{}", n.index()), str::to_owned)
    };
    let mut skin_ibms: HashMap<usize, Mat4> = HashMap::new();
    let mut skin_nodes: Vec<usize> = Vec::new();
    // The inverse bind matrices of every skin, as the file has them.
    let mut skins: Vec<Vec<Mat4>> = Vec::new();
    for skin in document.skins() {
        let joints: Vec<usize> = skin.joints().map(|j| j.index()).collect();
        let mut ibms: Vec<Mat4> = match skin.inverse_bind_matrices() {
            Some(a) => accessors.plain(a.index(), "inverse bind matrices")?,
            None => Vec::new(),
        };
        if !ibms.is_empty() && ibms.len() < joints.len() {
            return Err(invalid(format!(
                "glTF: skin {} has {} inverse bind matrices for {} joints",
                skin.index(),
                ibms.len(),
                joints.len()
            )));
        }
        ibms.resize(joints.len(), IDENTITY);
        // An armature that mirrors or scales the mesh (centimetres, −1 to
        // make a left hand of a right one) is part of the pose, not of the
        // bind matrices: the bind pose of the scene has it.
        let above = armature(&joints, &ibms, world);
        let below = math::invert(&above);
        for (&joint, ibm) in joints.iter().zip(&ibms) {
            skin_ibms
                .entry(joint)
                .or_insert_with(|| multiply(ibm, &below));
            skin_nodes.push(joint);
        }
        skins.push(ibms);
    }
    let is_joint: Vec<bool> = if document.skins().len() > 0 {
        (0..node_count)
            .map(|i| skin_ibms.contains_key(&i))
            .collect()
    } else {
        document
            .nodes()
            .map(|n| n.mesh().is_none() && n.camera().is_none())
            .collect()
    };
    for node in &order {
        let i = node.index();
        if let (true, Some(name)) = (
            node.mesh().is_none() && node.camera().is_none() && !skin_ibms.contains_key(&i),
            node.name(),
        ) {
            let at = math::translation_of(&world(i));
            if at.iter().all(|v| v.is_finite()) {
                model.points.push((name.to_owned(), at));
            }
        }
    }
    // Joints in hierarchy order, so that parents come first.
    for node in &order {
        if !is_joint[node.index()] {
            continue;
        }
        let name = node_name(node);
        if joint_index.contains_key(&name) {
            continue;
        }
        let i = node.index();
        let parent = {
            let mut p = parent_of[i];
            while let Some(n) = p {
                if is_joint[n] && joint_names.contains_key(&n) {
                    break;
                }
                p = parent_of[n];
            }
            p
        };
        let local = match parent {
            Some(p) => multiply(&math::invert(&world(p)), &world(i)),
            None => world(i),
        };
        let inverse_bind = skin_ibms
            .get(&i)
            .copied()
            .unwrap_or_else(|| math::invert(&world(i)));
        model.joints.push(SceneJoint {
            name: name.clone(),
            parent: parent
                .and_then(|p| joint_names.get(&p))
                .and_then(|n| joint_index.get(n).copied()),
            local,
            inverse_bind,
        });
        joint_index.insert(name.clone(), model.joints.len() - 1);
        joint_names.insert(i, name);
        joint_node.push(i);
    }
    // Skin joints outside the scene graph walk.
    for &i in &skin_nodes {
        let node = document.nodes().nth(i).expect("skin joint index");
        let name = node_name(&node);
        if !joint_index.contains_key(&name) {
            model.joints.push(SceneJoint {
                name: name.clone(),
                parent: None,
                local: world(i),
                inverse_bind: skin_ibms[&i],
            });
            joint_index.insert(name.clone(), model.joints.len() - 1);
            joint_names.insert(i, name);
            joint_node.push(i);
        }
    }
    if model.joints.len() > usize::from(u16::MAX) {
        return Err(invalid(format!("glTF: {} joints", model.joints.len())));
    }
    let binds: Vec<Mat4> = model
        .joints
        .iter()
        .map(|j| math::invert(&j.inverse_bind))
        .collect();

    for node in &order {
        let Some(mesh) = node.mesh() else { continue };
        let node_world = world(node.index());
        if model.name.is_empty() {
            model.name = mesh.name().or(node.name()).unwrap_or("model").to_owned();
        }
        // Joint numbers of this node's skin → global joint list, with the
        // transform from the skin's bind space to the scene's (several skins
        // may bind the same joint in other places).
        let skin: Option<Vec<(usize, Mat4)>> = node.skin().map(|skin| {
            skin.joints()
                .zip(&skins[skin.index()])
                .map(|(joint, ibm)| {
                    let global = joint_index[&node_name(&joint)];
                    (global, multiply(&binds[global], ibm))
                })
                .collect()
        });
        let object = object_name(node, &mesh);
        let several = mesh.primitives().len() > 1;
        // The names are where every exporter writes them; the format has no
        // place for them.
        let shape_keys: Vec<String> = data.raw["meshes"][mesh.index()]["extras"]["targetNames"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .map(|n| n.as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        for primitive in mesh.primitives() {
            let name = if several {
                format!("{object}.{}", primitive.index())
            } else {
                object.clone()
            };
            let uv = primitive
                .material()
                .index()
                .and_then(|m| base_uv.get(m).copied())
                .unwrap_or_default();
            match read_primitive(
                &primitive,
                &accessors,
                &name,
                skin.as_deref(),
                &node_world,
                uv,
                &shape_keys,
            ) {
                Ok(Some((geometry, mut warnings))) => {
                    model.warnings.append(&mut warnings);
                    model
                        .part_nodes
                        .push(node.name().unwrap_or_default().to_owned());
                    model.parts.push(GltfPart {
                        name,
                        object: object.clone(),
                        material: primitive.material().index(),
                        geometry,
                    });
                }
                Ok(None) => model.warnings.push(format!(
                    "part `{name}`: {:?} primitives are skipped",
                    primitive.mode()
                )),
                Err(e) => return Err(e),
            }
        }
    }

    // Animations of joint nodes.
    let joint_of_node: HashMap<usize, usize> = joint_node
        .iter()
        .enumerate()
        .map(|(j, &n)| (n, j))
        .collect();
    let mut samples_left = MAX_SAMPLES;
    let mut morphs = false;
    for animation in document.animations() {
        let mut keys: HashMap<usize, [Option<Keys>; 3]> = HashMap::new();
        let mut end = 0f32;
        let mut start = f32::INFINITY;
        for channel in animation.channels() {
            morphs |= channel.target().property() == gltf::animation::Property::MorphTargetWeights;
            let Some(&joint) = joint_of_node.get(&channel.target().node().index()) else {
                continue;
            };
            use gltf::animation::{Interpolation, Property};
            let sampler = channel.sampler();
            let output = sampler.output().index();
            let (slot, values): (usize, Vec<Vec<f32>>) = match channel.target().property() {
                Property::Rotation => (0, vectors(accessors.units::<4>(output, "rotations")?)),
                Property::Translation => {
                    (1, vectors(accessors.floats::<3>(output, "translations")?))
                }
                Property::Scale => (2, vectors(accessors.floats::<3>(output, "scales")?)),
                Property::MorphTargetWeights => continue,
            };
            let times: Vec<f32> = accessors
                .plain::<1>(sampler.input().index(), "key times")?
                .into_iter()
                .map(|[t]| t)
                .collect();
            // Cubic keys are an in-tangent, a value and an out-tangent.
            let (values, tangents) = if sampler.interpolation() == Interpolation::CubicSpline {
                split_cubic(values)
            } else {
                (values, Vec::new())
            };
            let step = sampler.interpolation() == Interpolation::Step;
            let name = animation.name().unwrap_or("");
            if values.len() != times.len() {
                model.warnings.push(format!(
                    "animation `{name}`: a channel has {} keys for {} times; skipped",
                    values.len(),
                    times.len()
                ));
                continue;
            }
            if !valid_times(&times)
                || values
                    .iter()
                    .chain(tangents.iter().flatten())
                    .flatten()
                    .any(|v| !v.is_finite())
            {
                model.warnings.push(format!(
                    "animation `{name}`: a channel has key times or values that are not \
                     ascending numbers; skipped"
                ));
                continue;
            }
            end = end.max(*times.last().unwrap_or(&0.0));
            start = start.min(times[0]);
            keys.entry(joint).or_default()[slot] = Some(Keys {
                times,
                values,
                tangents,
                step,
            });
        }
        if keys.is_empty() {
            continue;
        }
        // Clips start at their first key.
        let start = if start.is_finite() {
            start.max(0.0)
        } else {
            0.0
        };
        let seconds = (end - start).max(0.0);
        let frames = ((seconds * SAMPLE_RATE).round() as usize).saturating_add(1);
        let samples = frames.saturating_mul(keys.len());
        if samples > samples_left {
            model.warnings.push(format!(
                "animation `{}` lasts {seconds} s and is too long to read; skipped",
                animation.name().unwrap_or("")
            ));
            continue;
        }
        samples_left -= samples;
        let mut tracks: Vec<JointTrack> = keys
            .into_iter()
            .map(|(joint, [r, t, s])| {
                // Channels animate the node's own local transform; nodes that
                // are not joints between the joint and its parent joint (an
                // armature node) are a fixed offset in front of it.
                let node = joint_node[joint];
                let rest = math::decompose(&locals[node]);
                let above = model.joints[joint]
                    .parent
                    .map_or(IDENTITY, |p| world(joint_node[p]));
                let offset = match parent_of[node] {
                    Some(p) => multiply(&math::invert(&above), &world(p)),
                    None => math::invert(&above),
                };
                let offset = if offset
                    .iter()
                    .zip(&IDENTITY)
                    .all(|(a, b)| (a - b).abs() < 1e-6)
                {
                    None
                } else {
                    Some(offset)
                };
                let sample = |k: &Option<Keys>, f: usize, rest: &[f32]| -> Vec<f32> {
                    match k {
                        Some(k) => {
                            sample_keys(k, start + f as f32 / SAMPLE_RATE, k.values[0].len() == 4)
                        }
                        None => rest.to_vec(),
                    }
                };
                let mut track = JointTrack {
                    joint,
                    ..Default::default()
                };
                for f in 0..frames {
                    let q = sample(&r, f, &rest.1);
                    let q = math::quat_normalize([q[0], q[1], q[2], q[3]]);
                    let v = sample(&t, f, &rest.0);
                    let tr = [v[0], v[1], v[2]];
                    let sc = if s.is_some() || offset.is_some() {
                        let v = sample(&s, f, &rest.2);
                        [v[0], v[1], v[2]]
                    } else {
                        [1.0; 3]
                    };
                    let (tr, q, sc) = match &offset {
                        Some(o) => math::decompose(&multiply(o, &math::compose(tr, q, sc))),
                        None => (tr, q, sc),
                    };
                    track.rotations.push(q);
                    track.translations.push(tr);
                    if s.is_some() || offset.is_some() {
                        track.scales.push(sc);
                    }
                }
                if track
                    .scales
                    .iter()
                    .all(|s| s.iter().all(|x| (x - 1.0).abs() < 1e-5))
                {
                    track.scales.clear();
                }
                track
            })
            .collect();
        tracks.sort_by_key(|t| t.joint);
        model.clips.push(SceneClip {
            name: animation
                .name()
                .map_or_else(|| format!("animation{}", animation.index()), str::to_owned),
            frame_rate: SAMPLE_RATE,
            tracks,
        });
    }
    if morphs {
        model.warnings.push(
            "animations of shape keys (morph targets) are not read; only bones move".to_owned(),
        );
    }
    model.finite()
}

/// Samples of all animations of a file: joints × frames.
const MAX_SAMPLES: usize = 10_000_000;

/// Key times that can be sampled: numbers, none before the one ahead of it.
pub(crate) fn valid_times(times: &[f32]) -> bool {
    times.iter().all(|t| t.is_finite()) && times.windows(2).all(|w| w[0] <= w[1])
}

pub(crate) fn vectors<const N: usize>(values: Vec<[f32; N]>) -> Vec<Vec<f32>> {
    values.into_iter().map(|v| v.to_vec()).collect()
}

/// Splits the output of a cubic sampler into values and their tangents.
pub(crate) fn split_cubic(values: Vec<Vec<f32>>) -> (Vec<Vec<f32>>, Vec<[Vec<f32>; 2]>) {
    let mut keys = Vec::with_capacity(values.len() / 3);
    let mut tangents = Vec::with_capacity(values.len() / 3);
    let mut values = values.into_iter();
    while let (Some(before), Some(value), Some(after)) =
        (values.next(), values.next(), values.next())
    {
        keys.push(value);
        tangents.push([before, after]);
    }
    (keys, tangents)
}

/// The transform the rest pose of a skin adds to the whole mesh, when it is
/// more than a movement: an armature that scales or mirrors. The identity
/// when the joints move the mesh differently (a pose) or only rigidly (a
/// character standing elsewhere in the first frame).
fn armature(joints: &[usize], ibms: &[Mat4], world: impl Fn(usize) -> Mat4) -> Mat4 {
    let mut moves = joints
        .iter()
        .zip(ibms)
        .map(|(&joint, ibm)| multiply(&world(joint), ibm));
    let Some(first) = moves.next() else {
        return IDENTITY;
    };
    let volume = math::determinant3(&first);
    if !first.iter().all(|v| v.is_finite()) || volume.abs() < 1e-18 || (volume - 1.0).abs() < 1e-3 {
        return IDENTITY;
    }
    let size = volume.abs().cbrt();
    let reach = 1.0 + first[12..15].iter().fold(0f32, |a, v| a.max(v.abs()));
    let same = |m: &Mat4| {
        (0..16).all(|i| (m[i] - first[i]).abs() < 1e-3 * if i < 12 { size } else { reach })
    };
    if moves.all(|m| same(&m)) {
        first
    } else {
        IDENTITY
    }
}

/// Where a texture takes its coordinates from: the set, and the transform
/// of `KHR_texture_transform` as two rows of `u`, `v`, `1`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct UvSource {
    set: u32,
    rows: [[f32; 3]; 2],
}

impl Default for UvSource {
    fn default() -> Self {
        Self {
            set: 0,
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        }
    }
}

impl UvSource {
    /// Of a texture reference of a material (its JSON).
    fn of(texture: Option<&serde_json::Value>) -> Self {
        let mut out = Self::default();
        let Some(texture) = texture else { return out };
        let set = |v: &serde_json::Value| v.get("texCoord")?.as_u64()?.try_into().ok();
        out.set = set(texture).unwrap_or(0);
        let Some(t) = texture
            .get("extensions")
            .and_then(|e| e.get("KHR_texture_transform"))
        else {
            return out;
        };
        out.set = set(t).unwrap_or(out.set);
        let pair = |name: &str, default: f32| {
            [0, 1].map(|i| {
                t.get(name)
                    .and_then(|v| v.get(i)?.as_f64())
                    .map_or(default, |v| v as f32)
            })
        };
        let (offset, scale) = (pair("offset", 0.0), pair("scale", 1.0));
        let angle = t.get("rotation").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let (sin, cos) = angle.sin_cos();
        out.rows = [
            [cos * scale[0], sin * scale[1], offset[0]],
            [-sin * scale[0], cos * scale[1], offset[1]],
        ];
        out
    }

    fn apply(&self, uv: &mut [[f32; 2]]) {
        if self.rows == Self::default().rows {
            return;
        }
        for t in uv {
            *t = self.rows.map(|r| r[0] * t[0] + r[1] * t[1] + r[2]);
        }
    }
}

fn world_of(
    i: usize,
    parent_of: &[Option<usize>],
    locals: &[Mat4],
    worlds: &mut [Option<Mat4>],
    depth: usize,
) -> Mat4 {
    if let Some(w) = worlds[i] {
        return w;
    }
    let w = match parent_of[i] {
        // A cycle (invalid file) ends at depth 256.
        Some(p) if depth < 256 => multiply(
            &world_of(p, parent_of, locals, worlds, depth + 1),
            &locals[i],
        ),
        _ => locals[i],
    };
    worlds[i] = Some(w);
    w
}

type Warnings = Vec<String>;

fn read_primitive(
    primitive: &gltf::Primitive<'_>,
    accessors: &Accessors<'_>,
    name: &str,
    skin_joints: Option<&[(usize, Mat4)]>,
    world: &Mat4,
    uv: UvSource,
    morph_names: &[String],
) -> Result<Option<(PartGeometry, Warnings)>> {
    use gltf::mesh::{Mode, Semantic};
    let mut warnings = Vec::new();
    let part = |e: Error| match e {
        Error::InvalidArgument(m) => invalid(format!("part `{name}`: {m}")),
        e => e,
    };
    let find = |semantic: Semantic| {
        // `Primitive::get` of the `gltf` crate.
        primitive.get(&semantic).map(|a| a.index())
    };
    let mode = primitive.mode();
    if !matches!(
        mode,
        Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
    ) {
        return Ok(None);
    }
    let positions: Vec<[f32; 3]> = accessors
        .floats(
            find(Semantic::Positions)
                .ok_or_else(|| invalid(format!("part `{name}` has no positions")))?,
            "positions",
        )
        .map_err(part)?;
    if positions.iter().flatten().any(|v| !v.is_finite()) {
        return Err(invalid(format!(
            "part `{name}`: a vertex position is not a number; clean the mesh up in the editor"
        )));
    }
    let n = positions.len();
    let indices: Vec<u32> = match primitive.indices() {
        Some(a) => accessors.indices(a.index()).map_err(part)?,
        None => (0..n as u32).collect(),
    };
    if indices.iter().any(|&i| i as usize >= n) {
        return Err(invalid(format!("part `{name}`: index out of range")));
    }
    let triangles: Vec<[u32; 3]> = match mode {
        Mode::Triangles => indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .collect(),
        Mode::TriangleStrip => indices
            .windows(3)
            .enumerate()
            .map(|(k, w)| {
                if k % 2 == 0 {
                    [w[0], w[1], w[2]]
                } else {
                    [w[1], w[0], w[2]]
                }
            })
            .collect(),
        _ => indices
            .windows(2)
            .skip(1)
            .map(|w| [indices[0], w[0], w[1]])
            .collect(),
    };
    let triangles: Vec<[u32; 3]> = triangles
        .into_iter()
        .filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
        .collect();
    let normals: Option<Vec<[f32; 3]>> = find(Semantic::Normals)
        .map(|a| accessors.floats(a, "normals"))
        .transpose()
        .map_err(part)?;
    let tangents: Option<Vec<[f32; 4]>> = find(Semantic::Tangents)
        .map(|a| accessors.floats(a, "tangents"))
        .transpose()
        .map_err(part)?;
    let read_uv = |set: u32| -> Result<Option<Vec<[f32; 2]>>> {
        find(Semantic::TexCoords(set))
            .map(|a| accessors.floats(a, "texture coordinates"))
            .transpose()
            .map_err(part)
    };
    // The first set of the game is the one the colour texture uses.
    let mut uv0 = read_uv(uv.set)?;
    if uv0.is_none() && uv.set != 0 {
        warnings.push(format!(
            "part `{name}`: its material uses texture coordinates {}, which the part lacks; \
             the first set is used",
            uv.set
        ));
        uv0 = read_uv(0)?;
    }
    if let Some(uv0) = &mut uv0 {
        uv.apply(uv0);
    }
    let uv1 = read_uv(if uv.set == 0 { 1 } else { 0 })?;
    let colors: Option<Vec<[u8; 4]>> = find(Semantic::Colors(0))
        .map(|a| accessors.colors(a, "vertex colours"))
        .transpose()
        .map_err(part)?;
    // Every attribute of a primitive has one value per vertex (glTF 2.0
    // §3.7.2.1); a file whose counts differ is not read.
    let same_length = |length: Option<usize>| -> Result<()> {
        match length {
            Some(l) if l != n => Err(invalid(format!(
                "part `{name}`: an attribute has another number of values than POSITION"
            ))),
            _ => Ok(()),
        }
    };
    same_length(normals.as_ref().map(Vec::len))?;
    same_length(tangents.as_ref().map(Vec::len))?;
    same_length(uv0.as_ref().map(Vec::len))?;
    same_length(uv1.as_ref().map(Vec::len))?;
    same_length(colors.as_ref().map(Vec::len))?;
    let mut morphs = Vec::new();
    for (k, target) in primitive.morph_targets().enumerate() {
        let Some(moves) = target.positions() else {
            continue;
        };
        let deltas: Vec<[f32; 3]> = accessors
            .floats(moves.index(), "the moves of a shape key")
            .map_err(part)?;
        same_length(Some(deltas.len()))?;
        // The parts of an object all list its keys, also those that do not
        // move them.
        if deltas.iter().flatten().any(|&v| v != 0.0) {
            morphs.push(PartMorph {
                name: (morph_names.get(k)).map_or_else(|| format!("key_{k}"), Clone::clone),
                deltas,
            });
        }
    }
    let mut geometry = PartGeometry {
        name: name.to_owned(),
        material_hash: 0,
        positions,
        normals,
        tangents,
        uv0,
        uv1,
        colors,
        skin: None,
        triangles,
        morphs,
    };
    let influences = match skin_joints.filter(|j| !j.is_empty()) {
        Some(map) => match (find(Semantic::Joints(0)), find(Semantic::Weights(0))) {
            (Some(j), Some(w)) => Some((
                map,
                accessors.joints(j, "joints").map_err(part)?,
                accessors.units::<4>(w, "weights").map_err(part)?,
            )),
            (None, None) => {
                warnings.push(format!(
                    "part `{name}`: skinned node without JOINTS_0/WEIGHTS_0; imported unskinned"
                ));
                None
            }
            (joints, _) => {
                return Err(invalid(format!(
                    "part `{name}`: {} without {}; the skin of the file is damaged",
                    if joints.is_some() {
                        "JOINTS_0"
                    } else {
                        "WEIGHTS_0"
                    },
                    if joints.is_some() {
                        "WEIGHTS_0"
                    } else {
                        "JOINTS_0"
                    },
                )));
            }
        },
        None => None,
    };
    let Some((map, joints, first_set)) = influences else {
        math::transform_geometry(world, &mut geometry);
        return Ok(Some((geometry, warnings)));
    };
    same_length(Some(joints.len()))?;
    same_length(Some(first_set.len()))?;
    // A second set of four, when the file has one.
    let more = match (find(Semantic::Joints(1)), find(Semantic::Weights(1))) {
        (Some(j), Some(w)) => {
            let j = accessors.joints(j, "joints").map_err(part)?;
            let w = accessors.units::<4>(w, "weights").map_err(part)?;
            same_length(Some(j.len()))?;
            same_length(Some(w.len()))?;
            Some((j, w))
        }
        _ => None,
    };
    let mut skin = Vec::with_capacity(n);
    let mut dropped = false;
    for (v, (j, w)) in joints.iter().zip(&first_set).enumerate() {
        let sets = [Some((j, w)), more.as_ref().map(|(j, w)| (&j[v], &w[v]))];
        let mut influences: Vec<(u16, f32)> = Vec::with_capacity(8);
        for (j, w) in sets.into_iter().flatten() {
            for k in 0..4 {
                if w[k] > 0.0 && w[k].is_finite() {
                    let (global, _) = map.get(j[k] as usize).ok_or_else(|| {
                        invalid(format!("part `{name}`: joint {} not in the skin", j[k]))
                    })?;
                    influences.push((*global as u16, w[k]));
                }
            }
        }
        if more.is_none() {
            // As the file has them.
            let sum: f32 = influences.iter().map(|i| i.1).sum();
            let mut one = weights::NONE;
            if sum > 0.0 && sum.is_finite() {
                for (k, (joint, weight)) in influences.into_iter().enumerate() {
                    one.0[k] = joint;
                    one.1[k] = weight / sum;
                }
            }
            skin.push(one);
        } else {
            let (four, d) = top_four(&mut influences);
            dropped |= d;
            skin.push(four.unwrap_or(weights::NONE));
        }
    }
    if dropped {
        warnings.push(format!(
            "part `{name}`: more than 4 weights per vertex; the 4 largest are used"
        ));
    }
    geometry.skin = Some(skin);
    let unweighted = weights::fill(&mut geometry, map[0].0 as u16);
    if unweighted > 0 {
        warnings.push(weights::warning(&format!("part `{name}`"), unweighted));
    }
    if !rebind(map, &mut geometry) {
        warnings.push(format!(
            "part `{name}`: its skin has another bind pose than the other skins of the file; \
             the vertices are moved to the common one"
        ));
    }
    Ok(Some((geometry, warnings)))
}

/// Moves a skinned part from the bind space of its skin to the scene's
/// (`map`: joint and transform per joint of the skin). False when the joints
/// move differently, so that each vertex goes by its weights.
fn rebind(map: &[(usize, Mat4)], g: &mut PartGeometry) -> bool {
    let near = |a: &Mat4, b: &Mat4| {
        let size = b[..12].iter().fold(1e-6f32, |a, v| a.max(v.abs()));
        let reach = 1.0 + b[12..15].iter().fold(0f32, |a, v| a.max(v.abs()));
        (0..16).all(|i| (a[i] - b[i]).abs() < 1e-4 * if i < 12 { size } else { reach })
    };
    let mut used: Vec<Option<Mat4>> = Vec::new();
    for &(joint, m) in map {
        if used.len() <= joint {
            used.resize(joint + 1, None);
        }
        used[joint] = Some(m);
    }
    let Some(skin) = g.skin.clone() else {
        return true;
    };
    let mut common: Option<Mat4> = None;
    let mut same = true;
    for (joints, weights) in &skin {
        for k in 0..4 {
            if weights[k] > 0.0
                && let Some(Some(m)) = used.get(usize::from(joints[k]))
            {
                match &common {
                    Some(c) => same &= near(m, c),
                    None => common = Some(*m),
                }
            }
        }
    }
    let Some(common) = common else { return true };
    if same {
        if !near(&common, &IDENTITY) {
            math::transform_geometry(&common, g);
        }
        return true;
    }
    for (v, (joints, weights)) in skin.iter().enumerate() {
        let mut m: Mat4 = [0.0; 16];
        for k in 0..4 {
            if weights[k] > 0.0
                && let Some(Some(j)) = used.get(usize::from(joints[k]))
            {
                for (m, j) in m.iter_mut().zip(j) {
                    *m += weights[k] * j;
                }
            }
        }
        let mut one = PartGeometry {
            positions: vec![g.positions[v]],
            normals: g.normals.as_ref().map(|n| vec![n[v]]),
            tangents: g.tangents.as_ref().map(|t| vec![t[v]]),
            morphs: (g.morphs.iter())
                .map(|t| PartMorph {
                    name: String::new(),
                    deltas: vec![t.deltas[v]],
                })
                .collect(),
            ..Default::default()
        };
        math::transform_geometry(&m, &mut one);
        g.positions[v] = one.positions[0];
        for (to, from) in g.morphs.iter_mut().zip(&one.morphs) {
            to.deltas[v] = from.deltas[0];
        }
        if let (Some(to), Some(from)) = (&mut g.normals, one.normals) {
            to[v] = from[0];
        }
        if let (Some(to), Some(from)) = (&mut g.tangents, one.tangents) {
            to[v] = from[0];
        }
    }
    false
}

fn flatten(m: [[f32; 4]; 4]) -> Mat4 {
    let mut out = [0f32; 16];
    for (c, col) in m.iter().enumerate() {
        out[4 * c..4 * c + 4].copy_from_slice(col);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::gltf_data::base64_decode;
    use super::*;
    use crate::scene::percent_decode;

    #[test]
    fn base64_and_percent() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("AAEC").unwrap(), [0, 1, 2]);
        assert_eq!(percent_decode("a%20b.png"), "a b.png");
    }

    /// Found by the fuzzer: the gltf crate panics on such an image.
    #[test]
    fn an_image_without_a_mime_type_is_a_warning() {
        let text = r#"{"asset":{"version":"2.0"},
            "buffers":[{"byteLength":4,"uri":"data:application/octet-stream;base64,AAECAw=="}],
            "bufferViews":[{"buffer":0,"byteLength":4}],
            "images":[{"bufferView":0}],
            "textures":[{"source":0}],
            "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}]}"#;
        let scene = read(text.as_bytes(), None).unwrap();
        assert_eq!(scene.materials.len(), 1);
        assert!(
            scene.warnings.iter().any(|w| w.contains("MIME")),
            "{:?}",
            scene.warnings
        );
    }

    /// Found by the fuzzer: the gltf crate panics on such positions.
    #[test]
    fn positions_without_an_accessor_are_an_error() {
        let text = r#"{"asset":{"version":"2.0"},
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#;
        let error = read(text.as_bytes(), None).unwrap_err().to_string();
        assert!(error.contains("accessor 0"), "{error}");
    }

    fn base64(data: &[u8]) -> String {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
            for k in 0..4 {
                if k <= chunk.len() {
                    out.push(ABC[(n >> (18 - 6 * k) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    /// A glTF with one skinned quad (a strip) under a translated node, a
    /// second node with an unskinned triangle, a material with an embedded
    /// PNG and two joints.
    fn sample(extra_weights: bool) -> Vec<u8> {
        let mut bin = Vec::new();
        let positions: [[f32; 3]; 4] = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]];
        for p in positions {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        for i in [0u16, 1, 2, 3] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        // joints (u8 × 4) and weights (f32 × 4)
        for j in [[0u8, 1, 0, 0], [0, 1, 0, 0], [1, 0, 0, 0], [1, 0, 0, 0]] {
            bin.extend_from_slice(&j);
        }
        for w in [
            [0.5f32, 0.5, 0., 0.],
            [1., 1., 0., 0.],
            [1., 0., 0., 0.],
            [1., 0., 0., 0.],
        ] {
            for v in w {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let png = crate::resource::pixels::encode_png(2, 2, &[255; 16]).unwrap();
        let weights1 = if extra_weights {
            r#","WEIGHTS_1":5,"JOINTS_1":4"#
        } else {
            ""
        };
        let json = format!(
            r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0, 3, 1]}}],
  "nodes": [
    {{"name": "body", "mesh": 0, "skin": 0, "translation": [5, 0, 0]}},
    {{"name": "root", "children": [2]}},
    {{"name": "m_pelvis"}},
    {{"name": "prop", "mesh": 1, "translation": [0, 0, 2], "scale": [2, 2, 2]}}
  ],
  "skins": [{{"joints": [1, 2]}}],
  "meshes": [
    {{"name": "body", "primitives": [{{"attributes": {{"POSITION": 0, "JOINTS_0": 2, "WEIGHTS_0": 3{weights1}}}, "indices": 1, "mode": 5, "material": 0}}]}},
    {{"name": "prop", "primitives": [{{"attributes": {{"POSITION": 0}}, "mode": 4}}]}}
  ],
  "materials": [{{"name": "skin_mat", "pbrMetallicRoughness": {{"baseColorTexture": {{"index": 0}}}}}}],
  "textures": [{{"source": 0}}],
  "images": [{{"uri": "data:image/png;base64,{png}"}}],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]}},
    {{"bufferView": 1, "componentType": 5123, "count": 4, "type": "SCALAR"}},
    {{"bufferView": 2, "componentType": 5121, "count": 4, "type": "VEC4"}},
    {{"bufferView": 3, "componentType": 5126, "count": 4, "type": "VEC4"}},
    {{"bufferView": 2, "componentType": 5121, "count": 4, "type": "VEC4"}},
    {{"bufferView": 3, "componentType": 5126, "count": 4, "type": "VEC4"}}
  ],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": 0, "byteLength": 48}},
    {{"buffer": 0, "byteOffset": 48, "byteLength": 8}},
    {{"buffer": 0, "byteOffset": 56, "byteLength": 16}},
    {{"buffer": 0, "byteOffset": 72, "byteLength": 64}}
  ],
  "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}]
}}"#,
            png = base64(&png),
            len = bin.len(),
            data = base64(&bin),
        );
        json.into_bytes()
    }

    #[test]
    fn reads_parts_materials_and_skins() {
        let model = read(&sample(false), None).unwrap();
        assert_eq!(model.name, "body");
        assert_eq!(model.parts.len(), 2);
        let body = &model.parts[0];
        assert_eq!(body.name, "body");
        // The strip 0 1 2 3 gives (0 1 2) and (2 1 3).
        assert_eq!(body.geometry.triangles, vec![[0, 1, 2], [2, 1, 3]]);
        // Skinned: the node transform does not apply.
        assert_eq!(body.geometry.positions[1], [1.0, 0.0, 0.0]);
        let skin = body.geometry.skin.as_ref().unwrap();
        assert_eq!(model.joints.len(), 2);
        assert_eq!(model.joints[1].name, "m_pelvis");
        assert_eq!(skin[0].0[..2], [0, 1]);
        assert_eq!(skin[1].1, [0.5, 0.5, 0.0, 0.0], "weights are normalised");
        let material = &model.materials[body.material.unwrap()];
        assert_eq!(material.name, "skin_mat");
        let (w, h, rgba) = material.base_color.as_ref().unwrap().rgba().unwrap();
        assert_eq!((w, h, rgba.len()), (2, 2, 16));
        // The prop is not skinned: its node transform applies.
        let prop = &model.parts[1];
        assert_eq!(prop.geometry.positions[1], [2.0, 0.0, 2.0]);
        assert!(prop.geometry.skin.is_none());
        assert_eq!(prop.geometry.triangles, vec![[0, 1, 2]]);
        assert!(model.warnings.is_empty(), "{:?}", model.warnings);
    }

    #[test]
    fn warns_about_more_than_four_weights() {
        let bytes = edited(|json| {
            for i in 0..4 {
                let nodes = json["nodes"].as_array_mut().unwrap();
                nodes.push(serde_json::json!({ "name": format!("joint{i}") }));
                let node = nodes.len() - 1;
                json["scenes"][0]["nodes"]
                    .as_array_mut()
                    .unwrap()
                    .push(node.into());
                json["skins"][0]["joints"]
                    .as_array_mut()
                    .unwrap()
                    .push(node.into());
            }
            for (set, joints, weights) in [
                (0, [0u8, 1, 2, 3], [0.1f32, 0.2, 0.02, 0.3]),
                (1, [4, 5, 0, 0], [0.25, 0.13, 0.0, 0.0]),
            ] {
                let vec4 = |kind: u32| serde_json::json!({ "componentType": kind, "count": 4, "type": "VEC4" });
                let j = put(json, &joints.repeat(4), vec4(5121));
                let w = put(json, &le(&weights.repeat(4)), vec4(5126));
                let attributes = &mut json["meshes"][0]["primitives"][0]["attributes"];
                attributes[format!("JOINTS_{set}")] = j.into();
                attributes[format!("WEIGHTS_{set}")] = w.into();
            }
        });
        let model = read(&bytes, None).unwrap();
        assert!(
            model
                .warnings
                .iter()
                .any(|w| w.contains("more than 4 weights")),
            "{:?}",
            model.warnings
        );
        // The strongest of both sets.
        let (joints, weights) = model.parts[0].geometry.skin.as_ref().unwrap()[0];
        let names = joints.map(|j| model.joints[usize::from(j)].name.as_str());
        assert_eq!(names, ["joint1", "joint2", "m_pelvis", "joint3"]);
        assert!((weights[0] - 0.3 / 0.88).abs() < 1e-5, "{weights:?}");

        // A second set on the same joints loses nothing: no warning.
        let model = read(&sample(true), None).unwrap();
        assert!(model.warnings.is_empty(), "{:?}", model.warnings);
        assert_eq!(
            model.parts[0].geometry.skin.as_ref().unwrap()[0].1[..2],
            [0.5, 0.5]
        );
    }

    #[test]
    fn rejects_bad_files() {
        assert!(read(b"not gltf", None).is_err());
        let text = String::from_utf8(sample(false)).unwrap();
        // External files need a folder, and may not leave it.
        let external = text.replacen("data:application/octet-stream;base64,", "../", 1);
        assert!(read(external.as_bytes(), None).is_err());
        assert!(read(external.as_bytes(), Some(std::path::Path::new("/tmp"))).is_err());
    }

    /// Found by the fuzzer: two normals for four positions made a part whose
    /// scene did not validate.
    #[test]
    fn attributes_must_have_a_value_for_every_vertex() {
        let text = String::from_utf8(sample(false)).unwrap();
        let short = text
            .replacen(
                r#"{"POSITION": 0}, "mode": 4"#,
                r#"{"POSITION": 0, "NORMAL": 6}, "mode": 4"#,
                1,
            )
            .replacen(
                r#""count": 4, "type": "VEC4"}
  ],"#,
                r#""count": 4, "type": "VEC4"},
    {"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3"}
  ],"#,
                1,
            );
        assert!(short.contains(r#""NORMAL": 6"#) && short.contains(r#""count": 2"#));
        let error = read(short.as_bytes(), None).unwrap_err().to_string();
        assert!(error.contains("another number of values"), "{error}");
        let full = short.replacen(
            r#""count": 2, "type": "VEC3""#,
            r#""count": 4, "type": "VEC3""#,
            1,
        );
        let model = read(full.as_bytes(), None).unwrap();
        model.validate().unwrap();
    }

    /// [`sample`] with a change to its JSON.
    fn edited(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let mut json = serde_json::from_slice(&sample(false)).unwrap();
        edit(&mut json);
        serde_json::to_vec(&json).unwrap()
    }

    /// Adds an accessor over new bytes to the JSON; its number.
    fn put(json: &mut serde_json::Value, bytes: &[u8], accessor: serde_json::Value) -> usize {
        let uri = format!("data:application/octet-stream;base64,{}", base64(bytes));
        let list = |json: &mut serde_json::Value, key: &str, v: serde_json::Value| {
            let list = json[key].as_array_mut().unwrap();
            list.push(v);
            list.len() - 1
        };
        let buffer = list(
            json,
            "buffers",
            serde_json::json!({ "byteLength": bytes.len(), "uri": uri }),
        );
        let view = list(
            json,
            "bufferViews",
            serde_json::json!({ "buffer": buffer, "byteLength": bytes.len() }),
        );
        let mut accessor = accessor;
        accessor["bufferView"] = view.into();
        list(json, "accessors", accessor)
    }

    fn le(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// Whether the triangles of a part turn towards its normals.
    fn faces_out(g: &PartGeometry) -> bool {
        let normals = g.normals.as_ref().unwrap();
        g.triangles.iter().all(|t| {
            let [a, b, c] = t.map(|i| g.positions[i as usize]);
            let (u, v) = (
                [0, 1, 2].map(|i| b[i] - a[i]),
                [0, 1, 2].map(|i| c[i] - a[i]),
            );
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let to = normals[t[0] as usize];
            n[0] * to[0] + n[1] * to[1] + n[2] * to[2] > 0.0
        })
    }

    fn with_normals(json: &mut serde_json::Value, mesh: usize) {
        let normals = put(
            json,
            &le(&[0.0, 0.0, 1.0].repeat(4)),
            serde_json::json!({ "componentType": 5126, "count": 4, "type": "VEC3" }),
        );
        json["meshes"][mesh]["primitives"][0]["attributes"]["NORMAL"] = normals.into();
    }

    #[test]
    fn mirrored_nodes_keep_their_faces_outside() {
        let prop = |scale: [i32; 3], above: [i32; 3]| {
            let bytes = edited(|json| {
                with_normals(json, 1);
                json["nodes"][3]["scale"] = serde_json::json!(scale);
                json["nodes"][3]
                    .as_object_mut()
                    .unwrap()
                    .remove("translation");
                let nodes = json["nodes"].as_array_mut().unwrap();
                nodes.push(serde_json::json!({ "children": [3], "scale": above }));
                json["scenes"][0]["nodes"] = serde_json::json!([0, 1, 4]);
            });
            read(&bytes, None).unwrap().parts[1].geometry.clone()
        };
        // The triangle in the file, then mirrored by the node, by the node
        // above it, and by both.
        for (own, above, x) in [
            ([1, 1, 1], [1, 1, 1], 1.0),
            ([-1, 1, 1], [1, 1, 1], -1.0),
            ([1, 1, 1], [-1, 1, 1], -1.0),
            ([-1, 1, 1], [-1, 1, 1], 1.0),
            ([-1, -1, -1], [1, 1, 1], -1.0),
        ] {
            let g = prop(own, above);
            assert_eq!(g.positions[1][0], x, "{own:?} {above:?}");
            assert!(faces_out(&g), "{own:?} {above:?}: {:?}", g.triangles);
        }
    }

    #[test]
    fn a_mirrored_armature_mirrors_the_mesh_and_the_bind_pose() {
        let bytes = edited(|json| {
            with_normals(json, 0);
            json["nodes"][1]["scale"] = serde_json::json!([-1, 1, 1]);
        });
        let model = read(&bytes, None).unwrap();
        let body = &model.parts[0].geometry;
        assert_eq!(body.positions[1], [-1.0, 0.0, 0.0]);
        assert!(faces_out(body), "{:?}", body.triangles);
        // The rest pose is the bind pose now.
        for (rest, joint) in model.rest_globals().iter().zip(&model.joints) {
            let bind = math::invert(&joint.inverse_bind);
            assert!(rest.iter().zip(&bind).all(|(a, b)| (a - b).abs() < 1e-5));
        }
    }

    #[test]
    fn small_scales_keep_normals() {
        let bytes = edited(|json| {
            with_normals(json, 1);
            json["nodes"][3]["scale"] = serde_json::json!([0.001, 0.001, 0.001]);
        });
        let model = read(&bytes, None).unwrap();
        assert_eq!(
            model.parts[1].geometry.normals.as_ref().unwrap()[0],
            [0.0, 0.0, 1.0]
        );
    }

    /// L00-01: the readers of the gltf crate panic on such types.
    #[test]
    fn wrong_accessor_types_and_ranges_are_errors() {
        let accessors = 6;
        for index in 0..accessors {
            for (key, value) in [
                ("componentType", serde_json::json!(5120)),
                ("componentType", serde_json::json!(5122)),
                ("componentType", serde_json::json!(5125)),
                ("componentType", serde_json::json!(5126)),
                ("type", serde_json::json!("SCALAR")),
                ("type", serde_json::json!("MAT4")),
                ("count", serde_json::json!(0)),
                ("count", serde_json::json!(5)),
                ("count", serde_json::json!(u64::MAX)),
                ("byteOffset", serde_json::json!(u64::MAX)),
            ] {
                let bytes = edited(|json| {
                    json["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_1"] = 5.into();
                    json["accessors"][index][key] = value.clone();
                });
                // Read or refused, never a panic.
                if let Ok(model) = read(&bytes, None) {
                    model.validate().unwrap();
                }
            }
        }
        for (key, value) in [
            ("byteStride", serde_json::json!(4)),
            ("byteLength", serde_json::json!(u64::MAX)),
            ("byteOffset", serde_json::json!(u64::MAX)),
        ] {
            let bytes = edited(|json| json["bufferViews"][0][key] = value.clone());
            assert!(read(&bytes, None).is_err(), "{key} {value}");
        }
        let bytes = edited(|json| {
            json["accessors"][2]["componentType"] = 5126.into();
        });
        let error = read(&bytes, None).unwrap_err().to_string();
        assert!(
            error.contains("part `body`") && error.contains("joints"),
            "{error}"
        );
    }

    #[test]
    fn found_crashes_are_errors() {
        // Colours of a type the gltf crate has no reader for (cargo-fuzz).
        let crash =
            include_bytes!("../../../../fuzz/seeds/model_formats/crash-gltf-attribute-types");
        assert_eq!(crash[0] % 5, 4);
        let _ = read(&crash[1..], None);
        // A header shorter than itself.
        let mut glb = b"glTF".to_vec();
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&3u32.to_le_bytes());
        glb.extend_from_slice(&[0; 16]);
        assert!(read(&glb, None).is_err());
        // Nodes in a ring.
        let bytes = edited(|json| {
            json["nodes"][2]["children"] = serde_json::json!([1]);
        });
        let error = read(&bytes, None).unwrap_err().to_string();
        assert!(error.contains("ancestor"), "{error}");
    }

    #[test]
    fn sparse_accessors_are_read_and_bounded() {
        // Vertex 1 of the prop moved to x = 7.
        let sparse = |count: u64| {
            edited(|json| {
                let index = put(json, &[1u8], serde_json::json!({}));
                let index = json["accessors"][index]["bufferView"].clone();
                let value = put(json, &le(&[7.0, 0.0, 0.0]), serde_json::json!({}));
                let value = json["accessors"][value]["bufferView"].clone();
                let accessors = json["accessors"].as_array_mut().unwrap();
                accessors.truncate(6);
                accessors.push(serde_json::json!({
                    "componentType": 5126, "count": count, "type": "VEC3",
                    "min": [0, 0, 0], "max": [7, 0, 0],
                    "sparse": {
                        "count": 1,
                        "indices": { "bufferView": index, "componentType": 5121 },
                        "values": { "bufferView": value }
                    }
                }));
                json["meshes"][1]["primitives"][0]["attributes"]["POSITION"] = 6.into();
                json["nodes"][3] = serde_json::json!({ "mesh": 1 });
            })
        };
        let model = read(&sparse(3), None).unwrap();
        assert_eq!(
            model.parts[1].geometry.positions,
            [[0.0; 3], [7.0, 0.0, 0.0], [0.0; 3]]
        );
        // Two thousand million zeros from 300 bytes of JSON.
        let error = read(&sparse(2_000_000_000), None).unwrap_err().to_string();
        assert!(error.contains("more than the file can hold"), "{error}");
    }

    /// The sample with an animation of its root joint.
    fn animated(times: &[f32], values: &[f32], path: &str, how: &str) -> Vec<u8> {
        edited(|json| {
            let input = put(
                json,
                &le(times),
                serde_json::json!({ "componentType": 5126, "count": times.len(), "type": "SCALAR",
                    "min": [0], "max": [1] }),
            );
            let width = if path == "rotation" { 4 } else { 3 };
            let output = put(
                json,
                &le(values),
                serde_json::json!({ "componentType": 5126, "count": values.len() / width,
                    "type": format!("VEC{width}") }),
            );
            json["animations"] = serde_json::json!([{
                "name": "move",
                "samplers": [{ "input": input, "output": output, "interpolation": how }],
                "channels": [{ "sampler": 0, "target": { "node": 1, "path": path } }]
            }]);
        })
    }

    #[test]
    fn cubic_animations_follow_their_tangents() {
        // From 0 to 0 in a second, leaving at 4 m/s and arriving at −4: the
        // curve rises to 1 in the middle, straight lines stay at 0.
        let bytes = animated(
            &[0.0, 1.0],
            &[
                0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0, // key 0: in, value, out
                -4.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, // key 1
            ],
            "translation",
            "CUBICSPLINE",
        );
        let model = read(&bytes, None).unwrap();
        let x: Vec<f32> = model.clips[0].tracks[0]
            .translations
            .iter()
            .map(|t| t[0])
            .collect();
        let top = x.iter().copied().fold(0f32, f32::max);
        assert!((top - 1.0).abs() < 0.01, "{x:?}");
        assert!(x[0].abs() < 1e-6 && x[x.len() - 1].abs() < 0.05, "{x:?}");
        // The clip importer agrees.
        let clip = &crate::import::anim::read_gltf(&bytes, None).unwrap()[0];
        let same = clip.joints[1].translations.as_ref().unwrap();
        for (a, b) in x.iter().zip(same) {
            assert!((a - b[0]).abs() < 1e-5);
        }
    }

    #[test]
    fn endless_animations_are_skipped_with_a_warning() {
        for end in [f32::INFINITY, f32::NAN, 3e38] {
            let bytes = animated(&[0.0, end], &[0.0; 6], "translation", "LINEAR");
            let model = read(&bytes, None).unwrap();
            assert!(model.clips.is_empty(), "{end}");
            assert!(
                model.warnings.iter().any(|w| w.contains("move")),
                "{:?}",
                model.warnings
            );
            let _ = crate::import::anim::read_gltf(&bytes, None);
        }
    }

    /// Found by the fuzzer; also what KHR_animation_pointer writes.
    #[test]
    fn channels_of_other_things_are_skipped() {
        let bytes = animated(&[0.0, 1.0], &[0.0; 6], "translation", "LINEAR");
        let mut json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let channels = json["animations"][0]["channels"].as_array_mut().unwrap();
        let mut others = vec![channels[0].clone(); 4];
        others[0]["target"] = serde_json::json!({ "path": "pointer" });
        others[1]["target"]["path"] = "tr:nslation".into();
        others[2]["target"]["node"] = 99.into();
        others[3]["sampler"] = 99.into();
        channels.extend(others);
        let model = read(&serde_json::to_vec(&json).unwrap(), None).unwrap();
        assert_eq!(model.clips.len(), 1);
        assert!(
            model.warnings.iter().any(|w| w.contains("4 channel(s)")),
            "{:?}",
            model.warnings
        );
    }

    #[test]
    fn colour_textures_choose_their_coordinates() {
        let model = |texture: serde_json::Value| {
            let bytes = edited(|json| {
                let kind = serde_json::json!({ "componentType": 5126, "count": 4, "type": "VEC2" });
                let first = put(json, &le(&[0.25; 8]), kind.clone());
                let second = put(json, &le(&[0.5; 8]), kind);
                let attributes = &mut json["meshes"][0]["primitives"][0]["attributes"];
                attributes["TEXCOORD_0"] = first.into();
                attributes["TEXCOORD_1"] = second.into();
                json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = texture;
                json["extensionsUsed"] = serde_json::json!(["KHR_texture_transform"]);
                json["extensionsRequired"] = serde_json::json!(["KHR_texture_transform"]);
            });
            let g = read(&bytes, None).unwrap().parts[0].geometry.clone();
            (g.uv0.unwrap()[0], g.uv1.unwrap()[0])
        };
        assert_eq!(
            model(serde_json::json!({ "index": 0 })),
            ([0.25; 2], [0.5; 2])
        );
        assert_eq!(
            model(serde_json::json!({ "index": 0, "texCoord": 1 })),
            ([0.5; 2], [0.25; 2])
        );
        let (uv, _) = model(serde_json::json!({ "index": 0, "extensions": {
            "KHR_texture_transform": { "offset": [0.5, 0.0], "scale": [2.0, 4.0] }
        }}));
        assert_eq!(uv, [1.0, 1.0]);
    }

    /// A03-15: the same joint bound in two places by two skins.
    #[test]
    fn skins_with_other_bind_matrices_meet_in_one_bind_pose() {
        let bytes = edited(|json| {
            let shifted = |x: f32| {
                let mut m = IDENTITY;
                m[12] = x;
                m
            };
            let mut skin = |x: f32| {
                let m = shifted(x);
                let bytes = le(&[m, m].concat());
                let kind = serde_json::json!({ "componentType": 5126, "count": 2, "type": "MAT4" });
                put(json, &bytes, kind)
            };
            let (a, b) = (skin(0.0), skin(10.0));
            json["skins"] = serde_json::json!([
                { "joints": [1, 2], "inverseBindMatrices": a },
                { "joints": [1, 2], "inverseBindMatrices": b }
            ]);
            json["nodes"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({ "mesh": 0, "skin": 1 }));
            json["scenes"][0]["nodes"] = serde_json::json!([0, 1, 4]);
        });
        let model = read(&bytes, None).unwrap();
        // The second skin puts its mesh 10 m along x.
        assert_eq!(model.parts[0].geometry.positions[1], [1.0, 0.0, 0.0]);
        assert_eq!(model.parts[1].geometry.positions[1], [11.0, 0.0, 0.0]);
        assert_eq!(model.joints[0].inverse_bind, IDENTITY);
    }

    #[test]
    fn damaged_skins_are_errors_and_missing_ones_warnings() {
        let bytes = edited(|json| json["accessors"][3]["count"] = 3.into());
        let error = read(&bytes, None).unwrap_err().to_string();
        assert!(error.contains("another number of values"), "{error}");
        let bytes = edited(|json| {
            let attributes = &mut json["meshes"][0]["primitives"][0]["attributes"];
            attributes.as_object_mut().unwrap().remove("JOINTS_0");
            attributes.as_object_mut().unwrap().remove("WEIGHTS_0");
        });
        let model = read(&bytes, None).unwrap();
        assert!(model.parts[0].geometry.skin.is_none());
        assert!(model.warnings.iter().any(|w| w.contains("unskinned")));
        // Like FBX: a part without weights goes to the first joint.
        let bytes = edited(|json| {
            let zero = put(
                json,
                &le(&[0.0; 16]),
                serde_json::json!({ "componentType": 5126, "count": 4, "type": "VEC4" }),
            );
            json["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"] = zero.into();
        });
        let model = read(&bytes, None).unwrap();
        assert!(
            model.warnings.iter().any(|w| w.contains("4 vertices")),
            "{:?}",
            model.warnings
        );
    }

    #[test]
    fn side_files_with_dots_are_read_and_do_not_leave_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("model");
        std::fs::create_dir(&inside).unwrap();
        let png = crate::resource::pixels::encode_png(2, 2, &[255; 16]).unwrap();
        std::fs::write(inside.join("wood..v2.png"), &png).unwrap();
        std::fs::write(dir.path().join("secret.png"), &png).unwrap();
        let image = |uri: &str| {
            let bytes = edited(|json| json["images"][0] = serde_json::json!({ "uri": uri }));
            read(&bytes, Some(&inside)).unwrap().materials[0]
                .base_color
                .is_some()
        };
        assert!(image("wood..v2.png"));
        assert!(!image("../secret.png"));
        assert!(!image("..%5Csecret.png"));
        assert!(!image("%5C%5Chost%5Cshare%5Csecret.png"));
    }

    #[test]
    fn textures_of_other_formats_leave_the_material() {
        let bytes = edited(|json| {
            json["textures"][0] =
                serde_json::json!({ "extensions": { "EXT_texture_webp": { "source": 0 } } });
            json["extensionsRequired"] = serde_json::json!(["EXT_texture_webp"]);
        });
        assert!(
            read(&bytes, None).unwrap().materials[0]
                .base_color
                .is_some()
        );
        let bytes = edited(|json| json["textures"][0] = serde_json::json!({}));
        let model = read(&bytes, None).unwrap();
        assert!(model.materials[0].base_color.is_none());
        assert!(!model.warnings.is_empty());
        let bytes = edited(|json| {
            json["extensionsRequired"] = serde_json::json!(["KHR_draco_mesh_compression"]);
        });
        let error = read(&bytes, None).unwrap_err().to_string();
        assert!(error.contains("without compression"), "{error}");
    }
}
