//! Importing animations into banks (`bnk`): reading glTF animations,
//! fitting them to a game skeleton and writing them as a clip.
//!
//! A file is read into [`SourceAnimation`]s (joints with a rest pose and
//! local samples at the game's 29.97 frames per second). [`retarget`] maps
//! the joints to the bones of the game skeleton by name and transfers each
//! joint's rotation relative to its rest pose in model space, so that a
//! skeleton with other bone axes or proportions still drives the game's
//! bones; translations move by the source's offset from its rest pose,
//! scaled by the ratio of the skeletons' heights. [`import_clip`] encodes
//! the tracks and replaces a clip of a bank or adds a new one with a named
//! entry.
//!
//! glTF is read here; FBX and USD go through the shared scene of stage 25
//! ([`crate::scene::read_file`]) and [`read_scene`].

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;

use super::gltf::{split_cubic, valid_times, vectors};
use super::gltf_data::{Accessors, GltfData};

use crate::hash::sdbm;
use crate::resource::anim::{
    AnimBank, BoneTrack, FRAME_RATE, SourceAnimation, SourceJoint, bone_set, find_skeleton,
};
use crate::resource::anim_encode::{EncodeOptions, encode_clip};
use crate::resource::anim_image::{BankImage, SHARED_PROPORTIONS};
use crate::resource::rcb::{Mat4, Rig, Skeleton};
use crate::scene::anim::{Keys, sample_keys};
use crate::scene::humanoid::Travel;
use crate::scene::rigmap::{BoneChoice, RigReport};
use crate::scene::{ModelFormat, Scene, math};
use crate::{Error, Result};

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

// ---------------------------------------------------------------------------
// Quaternion helpers (x, y, z, w).

type Quat = [f32; 4];
type Vec3 = [f32; 3];

const IDENTITY: Quat = [0.0, 0.0, 0.0, 1.0];

fn qnorm(q: Quat) -> Quat {
    let n = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if n > 1e-8 { q.map(|v| v / n) } else { IDENTITY }
}

/// Rotation and translation of an affine column-major matrix (scale removed).
fn decompose(m: &Mat4) -> (Quat, Vec3) {
    let col = |c: usize| {
        let v = [m[4 * c], m[4 * c + 1], m[4 * c + 2]];
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
        v.map(|x| x / n)
    };
    let (x, y, z) = (col(0), col(1), col(2));
    // Rotation matrix r[row][col].
    let r = [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]];
    let trace = r[0][0] + r[1][1] + r[2][2];
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            (r[2][1] - r[1][2]) / s,
            (r[0][2] - r[2][0]) / s,
            (r[1][0] - r[0][1]) / s,
            0.25 * s,
        ]
    } else if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
        let s = (1.0 + r[0][0] - r[1][1] - r[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (r[0][1] + r[1][0]) / s,
            (r[0][2] + r[2][0]) / s,
            (r[2][1] - r[1][2]) / s,
        ]
    } else if r[1][1] > r[2][2] {
        let s = (1.0 + r[1][1] - r[0][0] - r[2][2]).sqrt() * 2.0;
        [
            (r[0][1] + r[1][0]) / s,
            0.25 * s,
            (r[1][2] + r[2][1]) / s,
            (r[0][2] - r[2][0]) / s,
        ]
    } else {
        let s = (1.0 + r[2][2] - r[0][0] - r[1][1]).sqrt() * 2.0;
        [
            (r[0][2] + r[2][0]) / s,
            (r[1][2] + r[2][1]) / s,
            0.25 * s,
            (r[1][0] - r[0][1]) / s,
        ]
    };
    (qnorm(q), [m[12], m[13], m[14]])
}

// ---------------------------------------------------------------------------
// Reading.

/// Reads the animations of a file: glTF (`.glb`, `.gltf`) here, FBX and
/// USD (`.fbx`, `.usd`, `.usda`, `.usdc`, `.usdz`) through the scene reader.
pub fn read_animations(path: &Path) -> Result<Vec<SourceAnimation>> {
    match ModelFormat::from_path(path) {
        Some(ModelFormat::Glb | ModelFormat::Gltf) => {
            let bytes = std::fs::read(path).map_err(|e| Error::io(path, e))?;
            read_gltf(&bytes, path.parent())
        }
        Some(format) if format.has_skeletons() => read_scene(&crate::scene::read_file(path)?),
        _ => Err(invalid(format!(
            "{}: unknown animation file type (expected .glb, .gltf, .fbx, .usd, .usda, .usdc or .usdz)",
            path.display()
        ))),
    }
}

/// The clips of a scene (FBX, USD, …) as source animations: the joints with
/// their bind pose as the rest pose, samples resampled to [`FRAME_RATE`].
/// A joint keeps its own rest transform for what its track does not animate.
pub fn read_scene(scene: &Scene) -> Result<Vec<SourceAnimation>> {
    crate::scene::retarget::scene_animations(scene, FRAME_RATE)
}

/// Reads the animations of a glTF document. Every node is a joint; the rest
/// pose is the bind pose of the skin the node belongs to, else the node's own
/// transform (which a file may have saved in the middle of an animation).
pub fn read_gltf(bytes: &[u8], base: Option<&Path>) -> Result<Vec<SourceAnimation>> {
    let data = GltfData::open(bytes, base)?;
    let accessors = data.accessors();
    let document = &data.document;
    let parent = data.parents()?;
    let binds = bind_locals(document, &accessors, &parent)?;
    let joints: Vec<SourceJoint> = document
        .nodes()
        .map(|node| {
            let (t, r, _) = node.transform().decomposed();
            let (rest_rotation, rest_translation) =
                binds.get(&node.index()).copied().unwrap_or((qnorm(r), t));
            SourceJoint {
                name: node
                    .name()
                    .map_or_else(|| format!("node{}", node.index()), str::to_owned),
                parent: parent[node.index()],
                rest_rotation,
                rest_translation,
                rotations: None,
                translations: None,
            }
        })
        .collect();
    // Parents first: Blender writes children before their parents.
    let (joints, place) = parents_first(joints);
    let mut samples_left = MAX_SAMPLES;
    let mut out = Vec::new();
    for animation in document.animations() {
        let mut channels: HashMap<(usize, bool), Keys> = HashMap::new();
        let (mut start, mut end) = (f32::INFINITY, f32::NEG_INFINITY);
        for channel in animation.channels() {
            use gltf::animation::Property;
            let rotation = match channel.target().property() {
                Property::Rotation => true,
                Property::Translation => false,
                _ => continue,
            };
            let sampler = channel.sampler();
            let output = sampler.output().index();
            let values = if rotation {
                vectors(accessors.units::<4>(output, "rotations")?)
            } else {
                vectors(accessors.floats::<3>(output, "translations")?)
            };
            let times: Vec<f32> = accessors
                .plain::<1>(sampler.input().index(), "key times")?
                .into_iter()
                .map(|[t]| t)
                .collect();
            use gltf::animation::Interpolation;
            let (values, tangents) = if sampler.interpolation() == Interpolation::CubicSpline {
                split_cubic(values)
            } else {
                (values, Vec::new())
            };
            if values.len() != times.len() {
                return Err(invalid("glTF: animation input and output differ in length"));
            }
            let finite = |v: &Vec<f32>| v.iter().all(|v| v.is_finite());
            if !valid_times(&times) || !values.iter().chain(tangents.iter().flatten()).all(finite) {
                return Err(invalid(format!(
                    "glTF: animation `{}` has key times or values that are not ascending numbers",
                    animation.name().unwrap_or("")
                )));
            }
            if let (Some(&a), Some(&b)) = (times.first(), times.last()) {
                start = start.min(a);
                end = end.max(b);
            }
            channels.insert(
                (channel.target().node().index(), rotation),
                Keys {
                    times,
                    values,
                    tangents,
                    step: sampler.interpolation() == Interpolation::Step,
                },
            );
        }
        if channels.is_empty() || !start.is_finite() {
            continue;
        }
        let frames = (((end - start) * FRAME_RATE).round() as usize)
            .saturating_add(1)
            .min(100_000);
        samples_left = samples_left
            .checked_sub(frames.saturating_mul(channels.len()))
            .ok_or_else(|| {
                invalid("glTF: the animations of the file are too long; export fewer at once")
            })?;
        let mut anim = SourceAnimation {
            name: animation
                .name()
                .map_or_else(|| format!("animation{}", animation.index()), str::to_owned),
            frames,
            joints: joints.clone(),
            rest_of_nodes: false,
        };
        for ((node, rotation), channel) in &channels {
            let samples =
                (0..frames).map(|f| sample_keys(channel, start + f as f32 / FRAME_RATE, *rotation));
            let joint = &mut anim.joints[place[*node]];
            if *rotation {
                joint.rotations = Some(samples.map(|v| qnorm([v[0], v[1], v[2], v[3]])).collect());
            } else {
                joint.translations = Some(samples.map(|v| [v[0], v[1], v[2]]).collect());
            }
        }
        out.push(anim);
    }
    if out.is_empty() {
        return Err(invalid("the file has no animation"));
    }
    Ok(out)
}

/// The joints with every parent before its children, and where each went.
fn parents_first(joints: Vec<SourceJoint>) -> (Vec<SourceJoint>, Vec<usize>) {
    let n = joints.len();
    let same: Vec<usize> = (0..n).collect();
    if joints
        .iter()
        .enumerate()
        .all(|(i, j)| j.parent.is_none_or(|p| p < i))
    {
        return (joints, same);
    }
    let depth = |mut i: usize| {
        let mut depth = 0;
        while let Some(p) = joints[i].parent.filter(|_| depth <= n) {
            (i, depth) = (p, depth + 1);
        }
        depth
    };
    let mut order = same;
    order.sort_by_key(|&i| depth(i));
    let mut place = vec![0; n];
    for (to, &from) in order.iter().enumerate() {
        place[from] = to;
    }
    let sorted = order
        .iter()
        .map(|&i| SourceJoint {
            parent: joints[i].parent.map(|p| place[p]),
            ..joints[i].clone()
        })
        .collect();
    (sorted, place)
}

/// Samples of all animations of a file: channels × frames.
const MAX_SAMPLES: usize = 20_000_000;

/// The bind pose of the nodes that are joints of a skin with inverse bind
/// matrices, in their parents' space, where it differs from the transform of
/// the node.
fn bind_locals(
    document: &gltf::Document,
    accessors: &Accessors<'_>,
    parent: &[Option<usize>],
) -> Result<HashMap<usize, (Quat, Vec3)>> {
    let mut binds: HashMap<usize, Mat4> = HashMap::new();
    for skin in document.skins() {
        let Some(matrices) = skin.inverse_bind_matrices() else {
            continue;
        };
        let matrices = accessors.plain::<16>(matrices.index(), "inverse bind matrices")?;
        for (joint, m) in skin.joints().zip(matrices) {
            binds
                .entry(joint.index())
                .or_insert_with(|| math::invert(&m));
        }
    }
    let mut out = HashMap::new();
    if binds.is_empty() {
        return Ok(out);
    }
    let locals: Vec<Mat4> = document
        .nodes()
        .map(|n| {
            let m = n.transform().matrix();
            std::array::from_fn(|i| m[i / 4][i % 4])
        })
        .collect();
    // Nodes in order, parents first.
    let mut worlds: Vec<Option<Mat4>> = vec![None; locals.len()];
    for start in 0..locals.len() {
        let mut path = Vec::new();
        let mut at = Some(start);
        while let Some(i) = at.filter(|&i| worlds[i].is_none()) {
            path.push(i);
            at = parent[i];
        }
        for i in path.into_iter().rev() {
            // A joint is where its bind matrix puts it, whatever its pose.
            let above = parent[i].and_then(|p| worlds[p]);
            let world = above.map_or(locals[i], |w| math::multiply(&w, &locals[i]));
            worlds[i] = Some(binds.get(&i).copied().unwrap_or(world));
        }
    }
    for (&i, bind) in &binds {
        let above = parent[i].and_then(|p| worlds[p]);
        let local = above.map_or(*bind, |w| math::multiply(&math::invert(&w), bind));
        let ((r, t), (r0, t0)) = (decompose(&local), decompose(&locals[i]));
        let turn: f32 = r.iter().zip(&r0).map(|(a, b)| a * b).sum();
        let size = 1.0 + t0.iter().fold(0f32, |a, v| a.max(v.abs()));
        let moved = t.iter().zip(&t0).any(|(a, b)| (a - b).abs() > 1e-4 * size);
        if local.iter().all(|v| v.is_finite()) && (moved || turn.abs() < 1.0 - 1e-6) {
            out.insert(i, (r, t));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Retargeting: shared with `scene::anim::clips_to_game`.

pub use crate::scene::retarget::{RestPose, Retargeted, match_name};

/// Fits a source animation to `bones` (indices of `skeleton`): a track per
/// bone. `map` names source joints for game bones (game name → joint name)
/// before matching by name; the rest pose is reconciled automatically
/// ([`crate::scene::retarget::retarget`]).
pub fn retarget(
    source: &SourceAnimation,
    skeleton: &Skeleton,
    bones: &[usize],
    map: &HashMap<String, String>,
) -> Result<Retargeted> {
    crate::scene::retarget::retarget(
        source,
        skeleton,
        bones,
        &crate::scene::retarget::RetargetOptions {
            map: map.clone(),
            ..Default::default()
        },
    )
}

// ---------------------------------------------------------------------------
// Into a bank.

/// Where an imported animation goes.
#[derive(Debug, Clone, PartialEq)]
pub enum ClipTarget {
    /// Replace the animation of this clip (index in the bank): same name hash,
    /// bone set and flags.
    Replace(usize),
    /// Add a clip named `name` (its hash is SDBM of the lower-case name).
    Add {
        name: String,
        /// Also add a named entry `name` that plays the clip, so the game can
        /// ask for it by name.
        entry: bool,
        /// Priority of the entry's wrapper node.
        priority: u32,
        /// Copy flags (root motion, looping, bone set) from this clip;
        /// default: the first clip of the bank.
        like: Option<usize>,
    },
}

/// Import settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportOptions {
    pub encode: EncodeOptions,
    /// Override the clip's looping flag.
    pub looping: Option<bool>,
    /// Bone set of an added clip (hash); default: that of the `like` clip.
    pub bone_set: Option<u32>,
    /// Game bone name → source joint name, before matching by name.
    pub map: HashMap<String, String>,
    /// How the file's rest pose is reconciled with the skeleton.
    pub rest: RestPose,
    /// The skeleton of the file, as for models ([`crate::scene::rigmap`]).
    pub bones: BoneChoice,
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ImportSummary {
    /// `replace` or `add`.
    pub mode: String,
    pub clip: String,
    pub clip_index: usize,
    pub clip_hash: u32,
    pub frames: u32,
    pub bone_set: u32,
    pub bones: usize,
    pub mapped: Vec<String>,
    pub unmapped: Vec<String>,
    pub unused: Vec<String>,
    pub scale: f32,
    /// How the rest pose was reconciled (`AsIs`, `Axes`, `Retarget`).
    pub rest: String,
    pub looping: bool,
    pub scheme: u32,
    /// Error of the encoded clip against the retargeted tracks.
    pub max_angle: f32,
    pub max_translation: f32,
    pub streams_before: usize,
    pub streams_after: usize,
    pub bank_before: usize,
    pub bank_after: usize,
    pub entry: Option<String>,
    /// The skeleton of the file, when it is another program's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<RigReport>,
    pub warnings: Vec<String>,
}

/// A project file or an external edit addresses exactly one existing clip.
/// Refuse to guess a take, or to load buffers from outside the working file.
pub fn replace_glb_clip(
    data: &[u8],
    rigs: &[Rig],
    index: usize,
    bytes: &[u8],
    bones: &BoneChoice,
) -> Result<(Vec<u8>, ImportSummary)> {
    if !bytes.starts_with(b"glTF") {
        return Err(invalid("expected a self-contained binary GLB animation"));
    }
    let animations = read_gltf(bytes, None)?;
    let [source] = animations.as_slice() else {
        return Err(invalid(format!(
            "expected one animation per GLB file, found {}",
            animations.len()
        )));
    };
    import_clip(
        data,
        rigs,
        source,
        &ClipTarget::Replace(index),
        &ImportOptions {
            bones: bones.clone(),
            ..Default::default()
        },
    )
}

/// Writes `source` into the bank `data` as told by `target`; returns the new
/// bank and a summary.
pub fn import_clip(
    data: &[u8],
    rigs: &[Rig],
    source: &SourceAnimation,
    target: &ClipTarget,
    options: &ImportOptions,
) -> Result<(Vec<u8>, ImportSummary)> {
    let mut image = BankImage::parse(data)?;
    let bank = AnimBank::parse(data)?;
    if find_skeleton(rigs, image.skeleton).is_none() {
        return Err(invalid(format!(
            "no rig has skeleton {:08x}",
            image.skeleton
        )));
    }
    let mut summary = ImportSummary {
        bank_before: data.len(),
        scheme: options.encode.scheme,
        ..Default::default()
    };
    let (index, bone_set_hash) = match target {
        ClipTarget::Replace(i) => {
            let clip = image
                .clips
                .get(*i)
                .ok_or_else(|| invalid(format!("the bank has no clip {i}")))?;
            summary.mode = "replace".into();
            summary.streams_before = clip.streams.len();
            summary.clip = bank.clips[*i].display_name();
            (Some(*i), clip.bone_set())
        }
        ClipTarget::Add { name, like, .. } => {
            let like = like.unwrap_or(0);
            let template = image
                .clips
                .get(like)
                .ok_or_else(|| invalid(format!("the bank has no clip {like}")))?;
            summary.mode = "add".into();
            summary.clip = name.clone();
            (None, options.bone_set.unwrap_or(template.bone_set()))
        }
    };
    let bones = bone_set(rigs, bone_set_hash)
        .ok_or_else(|| invalid(format!("bone set {bone_set_hash:08x} is in no rig")))?;
    let model = match target {
        ClipTarget::Replace(i) => *i,
        ClipTarget::Add { like, .. } => like.unwrap_or(0),
    };
    let fitted = fit_clip(data, rigs, &image, &bank, source, bones, model, options)?;
    let encoded = encode_clip(&fitted.tracks, fitted.frames, &options.encode)?;
    // A body of another program is put on the shared proportions, whosever
    // the clip it is made after had.
    let shared = fitted.rig.as_ref().is_some_and(|r| r.fitted);
    let index = match (index, target) {
        (Some(i), _) => {
            image.replace_clip(i, &encoded)?;
            if shared
                && image.correction(i).is_some_and(|c| c == 0)
                && !image.set_correction(i, SHARED_PROPORTIONS)
            {
                summary.warnings.push(
                    "the clip in its place was made on the proportions of a woman and the bank \
                     says so: a woman will play the new one with the bones of a man"
                        .into(),
                );
            }
            i
        }
        (
            None,
            ClipTarget::Add {
                name,
                entry,
                priority,
                like,
            },
        ) => {
            let hash = sdbm(name.to_ascii_lowercase().as_bytes());
            if image.clip_index(hash).is_some() {
                return Err(invalid(format!("the bank already has a clip `{name}`")));
            }
            let mut record = image.clips[like.unwrap_or(0)].record_like(hash);
            record[0x14..0x18].copy_from_slice(&bone_set_hash.to_le_bytes());
            let i = image.add_clip(record, &encoded)?;
            if *entry {
                let correction = image
                    .correction(like.unwrap_or(0))
                    .filter(|_| !shared)
                    .unwrap_or(SHARED_PROPORTIONS);
                image.add_entry(name, i, *priority, correction)?;
                summary.entry = Some(name.clone());
            }
            i
        }
        (None, ClipTarget::Replace(_)) => unreachable!("replace has an index"),
    };
    if let Some(looping) = options.looping {
        image.clips[index].set_looping(looping);
        // Durations follow the flag.
        let encoded_again = crate::resource::anim_encode::EncodedClip {
            streams: image.clips[index].streams.clone(),
            format: image.clips[index].format(),
            frames: image.clips[index].frames(),
            ..Default::default()
        };
        image.replace_clip(index, &encoded_again)?;
    }
    let clip = &image.clips[index];
    let end_ticks = (clip.frames() as f32 - 1.0) * crate::resource::anim::TICKS_PER_FRAME;
    let late = clip
        .events
        .iter()
        .filter(|e| e.frame > end_ticks + 2.0)
        .count();
    if late > 0 {
        summary.warnings.push(format!(
            "{late} event(s) of the clip lie after its new end ({} frames)",
            clip.frames()
        ));
    }
    summary.warnings.extend(fitted.warnings);
    if !fitted.unmapped.is_empty() && fitted.rig.as_ref().is_some_and(|r| r.fitted) {
        summary.warnings.push(format!(
            "{} bone(s) of the set have no joint in the animation: the twist and hip bones are \
             moved with the arms and legs, the others (weapon, face) stand as in the first frame \
             of the clip it is made after",
            fitted.unmapped.len()
        ));
    } else if !fitted.unmapped.is_empty() {
        summary.warnings.push(format!(
            "{} bone(s) of the set have no joint in the animation and keep the bind pose",
            fitted.unmapped.len()
        ));
    }
    let out = image.encode()?;
    // The game's reader must decode the new clip.
    let check = AnimBank::parse(&out)?;
    let decoded = check.clips[index].decode(&out, bones)?;
    if decoded.len() != bones.len() {
        return Err(invalid("the written clip does not decode"));
    }
    summary.clip_index = index;
    summary.clip_hash = image.clips[index].hash();
    summary.frames = encoded.frames;
    summary.bone_set = bone_set_hash;
    summary.bones = bones.len();
    summary.mapped = fitted.mapped;
    summary.unmapped = fitted.unmapped;
    summary.unused = fitted.unused;
    summary.scale = fitted.scale;
    summary.rest = format!("{:?}", fitted.rest);
    summary.rig = fitted.rig;
    summary.looping = image.clips[index].looping();
    summary.max_angle = encoded.max_angle;
    summary.max_translation = encoded.max_translation;
    summary.streams_after = encoded.streams.len();
    summary.bank_after = out.len();
    Ok((out, summary))
}

/// Fits `source` to `bones` as it goes in the place of clip `model` of the
/// bank: what carries the character, and the bones another program's skeleton
/// lacks, are as in that clip.
#[allow(clippy::too_many_arguments)]
fn fit_clip(
    data: &[u8],
    rigs: &[Rig],
    image: &BankImage,
    bank: &AnimBank,
    source: &SourceAnimation,
    bones: &[usize],
    model: usize,
    options: &ImportOptions,
) -> Result<Retargeted> {
    let skeleton = find_skeleton(rigs, image.skeleton)
        .ok_or_else(|| invalid(format!("no rig has skeleton {:08x}", image.skeleton)))?;
    let clip = &image.clips[model];
    let carried = clip.root_motion().filter(|(b, _)| *b == 0);
    let old = bone_set(rigs, clip.bone_set())
        .and_then(|set| bank.clips[model].decode(data, set).ok())
        .unwrap_or_default();
    let mut hold: Vec<(Quat, Vec3)> = skeleton.bind_locals().iter().map(decompose).collect();
    for track in &old {
        if let (Some(to), Some(r), Some(t)) = (
            hold.get_mut(track.bone),
            track.rotations.first(),
            track.translations.first(),
        ) {
            *to = (qnorm(*r), *t);
        }
    }
    let mut fitted = crate::scene::retarget::retarget(
        source,
        skeleton,
        bones,
        &crate::scene::retarget::RetargetOptions {
            rest: options.rest,
            map: options.map.clone(),
            bones: options.bones.clone(),
            travel: match carried {
                None => Travel::Hips,
                Some(_) if options.looping.unwrap_or(clip.looping()) => Travel::Even,
                Some(_) => Travel::Under,
            },
            hold: Some(hold),
        },
    )?;
    if fitted.rig.as_ref().is_some_and(|r| r.fitted) && carried.is_some() {
        let way = |tracks: &[BoneTrack]| -> f32 {
            tracks
                .iter()
                .find(|t| t.bone == 0)
                .and_then(|t| Some((t.translations.first()?, t.translations.last()?)))
                .map_or(0.0, |(a, b)| {
                    ((b[0] - a[0]).powi(2) + (b[2] - a[2]).powi(2)).sqrt()
                })
        };
        let (was, now) = (way(&old), way(&fitted.tracks));
        if was > 0.05 && now < was * 0.2 {
            fitted.warnings.push(format!(
                "the clip it is made after carries the character {:.2} m, this one {:.2} m: the \
                 character will step on the spot (in Mixamo, download without `In Place`)",
                was * PERSON,
                now * PERSON
            ));
        }
    }
    Ok(fitted)
}

/// Height of a person of the game in metres: the skeleton is 1.0 high and the
/// rig scales it (`docs/formats/rig.md` §2, 0x38).
const PERSON: f32 = 1.88;

/// The tracks of a bank clip as a [`SourceAnimation`] on its skeleton: for
/// tests and for copying clips between banks.
pub fn source_from_tracks(
    name: &str,
    skeleton: &Skeleton,
    tracks: &[BoneTrack],
) -> SourceAnimation {
    let locals: Vec<(Quat, Vec3)> = skeleton.bind_locals().iter().map(decompose).collect();
    let frames = tracks.iter().map(|t| t.rotations.len()).max().unwrap_or(0);
    let mut joints: Vec<SourceJoint> = skeleton
        .bones
        .iter()
        .zip(&locals)
        .map(|(b, &(r, t))| SourceJoint {
            name: b.display_name(),
            parent: b.parent,
            rest_rotation: r,
            rest_translation: t,
            rotations: None,
            translations: None,
        })
        .collect();
    for t in tracks {
        if let Some(j) = joints.get_mut(t.bone) {
            j.rotations = Some(t.rotations.clone());
            j.translations = Some(t.translations.clone());
        }
    }
    SourceAnimation {
        name: name.to_owned(),
        frames,
        joints,
        rest_of_nodes: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn qmul(a: Quat, b: Quat) -> Quat {
        crate::scene::math::quat_mul(a, b)
    }

    fn qconj(q: Quat) -> Quat {
        crate::scene::math::quat_conjugate(q)
    }

    fn qrot(q: Quat, v: Vec3) -> Vec3 {
        let p = qmul(qmul(q, [v[0], v[1], v[2], 0.0]), qconj(q));
        [p[0], p[1], p[2]]
    }

    #[test]
    fn quaternion_helpers() {
        let q = qnorm([0.0, 0.0, (0.5f32).sin(), (0.5f32).cos()]); // 1 rad about Z
        let v = qrot(q, [1.0, 0.0, 0.0]);
        assert!((v[0] - 1f32.cos()).abs() < 1e-5 && (v[1] - 1f32.sin()).abs() < 1e-5);
        let m: Mat4 = {
            let (c, s) = (1f32.cos(), 1f32.sin());
            [
                c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 2.0, 3.0, 1.0,
            ]
        };
        let (r, t) = decompose(&m);
        assert!(crate::resource::anim_encode::quat_angle(r, q) < 1e-5);
        assert_eq!(t, [1.0, 2.0, 3.0]);
        let h = math::slerp(IDENTITY, q, 0.5);
        assert!((crate::resource::anim_encode::quat_angle(h, IDENTITY) - 0.5).abs() < 1e-4);
    }

    /// A03-11: a file saved in a pose (Blender writes the current one into
    /// the nodes) has its rest pose in the inverse bind matrices.
    #[test]
    fn the_rest_pose_comes_from_the_bind_matrices() {
        let q = axis([0.0, 0.0, 1.0], 1.2);
        let mut bin: Vec<f32> = vec![0.0, 1.0];
        bin.extend([q, q].concat());
        let identity = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let mut mid = identity;
        mid[13] = -1.0;
        bin.extend(identity);
        bin.extend(mid);
        let bytes: Vec<u8> = bin.iter().flat_map(|f| f.to_le_bytes()).collect();
        let document = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bytes.len()}],
            "bufferViews": [
                {"buffer": 0, "byteLength": 8},
                {"buffer": 0, "byteOffset": 8, "byteLength": 32},
                {"buffer": 0, "byteOffset": 40, "byteLength": 128}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR",
                 "min": [0.0], "max": [1.0]},
                {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"},
                {"bufferView": 2, "componentType": 5126, "count": 2, "type": "MAT4"}
            ],
            "nodes": [
                {"name": "root", "children": [1]},
                {"name": "mid", "translation": [0.0, 1.0, 0.0], "rotation": q}
            ],
            "skins": [{"joints": [0, 1], "inverseBindMatrices": 2}],
            "animations": [{
                "channels": [{"sampler": 0, "target": {"node": 1, "path": "rotation"}}],
                "samplers": [{"input": 0, "output": 1}]
            }]
        });
        let glb = crate::testing::glb(document, &bytes);
        let animations = read_gltf(&glb, None).unwrap();
        let joint = &animations[0].joints[1];
        assert!(crate::resource::anim_encode::quat_angle(joint.rest_rotation, IDENTITY) < 1e-4);
        assert!((joint.rest_translation[1] - 1.0).abs() < 1e-5);
        // The bone turns by the whole angle instead of standing still.
        let rotation = joint.rotations.as_ref().unwrap()[0];
        assert!((crate::resource::anim_encode::quat_angle(rotation, IDENTITY) - 1.2).abs() < 1e-3);
    }

    /// A chain of three bones going up Y, one unit apart.
    fn chain() -> Skeleton {
        use crate::resource::rcb::Bone;
        let bone = |name: &'static str, parent: Option<usize>, y: f32| Bone {
            hash: sdbm(name.as_bytes()),
            name: Some(name),
            parent,
            bind_index: -1,
            bind_type: 1,
            inverse_bind: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -y, 0.0, 1.0,
            ],
        };
        Skeleton {
            name_hash: 0,
            name: "chain".into(),
            bones: vec![
                bone("root", None, 0.0),
                bone("mid", Some(0), 1.0),
                bone("tip", Some(1), 2.0),
            ],
        }
    }

    fn axis(axis: Vec3, a: f32) -> Quat {
        let s = (a / 2.0).sin();
        [axis[0] * s, axis[1] * s, axis[2] * s, (a / 2.0).cos()]
    }

    #[test]
    fn retargets_across_bone_axes_and_sizes() {
        let skeleton = chain();
        // The animation in model space: the root turns about Y and rises,
        // the middle bone bends about Z.
        let frames = 5;
        let world = |f: usize| -> Vec<Quat> {
            let a = f as f32 * 0.3;
            let g0 = axis([0.0, 1.0, 0.0], a);
            let g1 = qmul(g0, axis([0.0, 0.0, 1.0], a));
            vec![g0, g1, g1]
        };
        // A source skeleton twice as big whose joints have other axes:
        // rest rotation A_j in model space.
        let rest: Vec<Quat> = vec![
            axis([1.0, 0.0, 0.0], 0.7),
            axis([0.0, 0.0, 1.0], -1.1),
            axis([0.0, 1.0, 0.0], 2.0),
        ];
        let positions: [Vec3; 3] = [[0.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 4.0, 0.0]];
        let mut joints = Vec::new();
        for j in 0..3usize {
            let parent = j.checked_sub(1);
            let (pr, pp) = parent.map_or((IDENTITY, [0.0; 3]), |p| (rest[p], positions[p]));
            let d = [
                positions[j][0] - pp[0],
                positions[j][1] - pp[1],
                positions[j][2] - pp[2],
            ];
            joints.push(SourceJoint {
                name: ["Rig:root", "Rig:mid", "Rig:tip"][j].into(),
                parent,
                rest_rotation: qmul(qconj(pr), rest[j]),
                rest_translation: qrot(qconj(pr), d),
                rotations: Some(Vec::new()),
                translations: None,
            });
        }
        let mut rise = Vec::new();
        for f in 0..frames {
            // Source globals: the same change from rest as the target's.
            let g: Vec<Quat> = (0..3).map(|j| qmul(world(f)[j], rest[j])).collect();
            for j in 0..3usize {
                let p = j.checked_sub(1).map_or(IDENTITY, |p| g[p]);
                joints[j]
                    .rotations
                    .as_mut()
                    .unwrap()
                    .push(qnorm(qmul(qconj(p), g[j])));
            }
            rise.push([0.0, f as f32 * 0.2, 0.0]);
        }
        joints[0].translations = Some(rise);
        let source = SourceAnimation {
            name: "test".into(),
            frames,
            joints,
            rest_of_nodes: false,
        };
        let out = retarget(&source, &skeleton, &[0, 1, 2], &HashMap::new()).unwrap();
        assert!((out.scale - 0.5).abs() < 1e-5, "{}", out.scale);
        assert!(out.unmapped.is_empty());
        for f in 0..frames {
            let w = world(f);
            let expect = [w[0], qmul(qconj(w[0]), w[1]), qmul(qconj(w[1]), w[2])];
            for (b, want) in expect.iter().enumerate() {
                let got = out.tracks[b].rotations[f];
                assert!(
                    crate::resource::anim_encode::quat_angle(got, *want) < 1e-4,
                    "frame {f} bone {b}: {got:?} vs {want:?}"
                );
            }
            // The root rises by half the source's rise.
            assert!((out.tracks[0].translations[f][1] - f as f32 * 0.1).abs() < 1e-5);
            assert!((out.tracks[1].translations[f][1] - 1.0).abs() < 1e-5);
        }
    }

    /// Clips of the game skeleton written as FBX and USD (stage 25) come
    /// back as the same tracks through [`read_animations`] and [`retarget`].
    #[test]
    fn reads_fbx_and_usd_animations() {
        let skeleton = chain();
        let frames = 7;
        let mut tracks = Vec::new();
        for (b, axis_of) in [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]
            .into_iter()
            .enumerate()
        {
            let rest_y = if b == 0 { 0.0 } else { 1.0 };
            tracks.push(BoneTrack {
                bone: b,
                rotations: (0..frames)
                    .map(|f| axis(axis_of, 0.2 * f as f32 + 0.1 * b as f32))
                    .collect(),
                translations: (0..frames)
                    .map(|f| {
                        let rise = if b == 0 { 0.05 * f as f32 } else { 0.0 };
                        [0.0, rest_y + rise, 0.0]
                    })
                    .collect(),
            });
        }
        let scene = crate::scene::anim::clips_scene(
            &skeleton,
            &[("wave".into(), tracks.clone())],
            FRAME_RATE,
        );
        let dir = tempfile::tempdir().unwrap();
        for ext in ["fbx", "usda", "usdc", "usdz"] {
            let path = dir.path().join(format!("wave.{ext}"));
            crate::scene::write_file(&scene, &path, None).unwrap();
            let animations = read_animations(&path).unwrap();
            assert_eq!(animations.len(), 1, "{ext}");
            assert_eq!(animations[0].frames, frames, "{ext}");
            let out = retarget(&animations[0], &skeleton, &[0, 1, 2], &HashMap::new()).unwrap();
            assert!(out.unmapped.is_empty(), "{ext}: {:?}", out.unmapped);
            assert!((out.scale - 1.0).abs() < 1e-4, "{ext}: {}", out.scale);
            for (got, want) in out.tracks.iter().zip(&tracks) {
                for f in 0..frames {
                    let angle = crate::resource::anim_encode::quat_angle(
                        got.rotations[f],
                        want.rotations[f],
                    );
                    assert!(angle < 1e-3, "{ext} bone {} frame {f}: {angle}", got.bone);
                    let (a, b) = (got.translations[f], want.translations[f]);
                    assert!(
                        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4),
                        "{ext} bone {} frame {f}: {a:?} vs {b:?}",
                        got.bone
                    );
                }
            }
        }
        let obj = dir.path().join("wave.obj");
        assert!(read_animations(&obj).is_err());
    }

    #[test]
    fn matches_names_without_namespaces() {
        assert_eq!(match_name("mixamorig:Hips"), "hips");
        assert_eq!(match_name("Armature|Spine"), "spine");
    }
}
