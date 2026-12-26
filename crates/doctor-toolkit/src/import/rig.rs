//! A model on the skeleton of another program, made ready for the import: its
//! joints become bones of the game ([`crate::scene::rigmap`]) and its
//! vertices move into the pose and the proportions the game binds its own
//! models in ([`crate::scene::humanoid`]). What comes out is a scene as if
//! made on the game's skeleton; [`super::model::plan`] goes on from there.

use super::objects;
use crate::export::gltf::AssetSource;
use crate::resource::mesh_build::PartGeometry;
use crate::resource::rcb::{Mat4, Rig, Skeleton};
use crate::scene::humanoid::{self, Fit};
use crate::scene::rigmap::{self, BoneChoice, Mapping, Pose, RigReport};
use crate::scene::{Scene, SceneJoint, math, top_four};
use crate::{Error, Result};

/// A model on bones of the game.
#[derive(Debug, Clone)]
pub struct Rigged {
    pub scene: Scene,
    pub report: RigReport,
    pub skeleton: Skeleton,
    pub warnings: Vec<String>,
}

/// The skeleton of the game a map is for: `first` (the replaced model's) when
/// it has the bones, else that of a rig, one the clips of the game are made
/// for before the others.
pub fn skeleton_for(rigs: &[Rig], first: Option<Skeleton>, mapping: &Mapping) -> Option<Skeleton> {
    let has = |s: &Skeleton| {
        mapping
            .bones
            .iter()
            .flatten()
            .filter(|h| s.bones.iter().any(|b| b.hash == **h))
            .count()
    };
    let wanted = mapping.bones.iter().flatten().count();
    if let Some(s) = first.filter(|s| has(s) == wanted) {
        return Some(s);
    }
    let (uniform, other): (Vec<&Rig>, Vec<&Rig>) = rigs.iter().partition(|r| r.is_uniform());
    uniform
        .into_iter()
        .chain(other)
        .flat_map(|r| &r.skeletons)
        .map(|s| (has(s), s))
        // The first of the best.
        .fold(None, |best: Option<(usize, &Skeleton)>, one| match best {
            Some(b) if b.0 >= one.0 => Some(b),
            _ => Some(one),
        })
        .filter(|(n, _)| *n > 0)
        .map(|(_, s)| s.clone())
}

/// Joints of `scene` that carry weight.
pub(crate) fn weighted(scene: &Scene) -> Vec<bool> {
    let mut used = vec![false; scene.joints.len()];
    for part in &scene.parts {
        for (j, w) in part.geometry.skin.iter().flatten() {
            for k in 0..4 {
                if w[k] > 0.0
                    && let Some(u) = used.get_mut(usize::from(j[k]))
                {
                    *u = true;
                }
            }
        }
    }
    used
}

/// Puts `scene` on the bones of the game. `Ok(None)`: it is on them already
/// (or has no weights), and nothing was asked for.
pub fn prepare(
    assets: &mut dyn AssetSource,
    first: Option<Skeleton>,
    scene: &Scene,
    choice: &BoneChoice,
) -> Result<Option<Rigged>> {
    if !scene.is_skinned() {
        return Ok(None);
    }
    let joints: Vec<(&str, Option<usize>)> = scene
        .joints
        .iter()
        .map(|j| (j.name.as_str(), j.parent))
        .collect();
    let Some(mapping) = rigmap::resolve(&joints, choice)? else {
        if choice.pose == Pose::Fit {
            return Err(Error::InvalidArgument(
                "the skeleton of the file is not recognised, so the model cannot be moved into \
                 the pose of the game: give a bone map (--bone-map FILE) or bones (--bone \
                 JOINT=BONE)"
                    .into(),
            ));
        }
        return Ok(None);
    };
    let used = weighted(scene);
    let loose = (0..used.len()).any(|j| used[j] && mapping.bones[j].is_none());
    if !mapping.foreign() && choice.is_default() && !loose {
        return Ok(None);
    }
    let skeleton = skeleton_for(assets.rigs(), first, &mapping).ok_or_else(|| {
        Error::InvalidArgument(
            "no skeleton of the game has the bones the joints of the file are given to".into(),
        )
    })?;
    on_skeleton(scene, &mapping, skeleton, choice.pose, &used).map(Some)
}

pub(crate) fn on_skeleton(
    scene: &Scene,
    mapping: &Mapping,
    skeleton: Skeleton,
    pose: Pose,
    used: &[bool],
) -> Result<Rigged> {
    let mut warnings = Vec::new();
    let on = mapping.on(&skeleton)?;
    let at: Vec<[f32; 3]> = scene
        .joints
        .iter()
        .map(|j| math::translation_of(&math::invert(&j.inverse_bind)))
        .collect();
    let shares = mapping.shares(&skeleton, &on, &at);
    if let Some(j) = (0..used.len()).find(|&j| used[j] && shares[j].is_empty()) {
        return Err(Error::InvalidArgument(format!(
            "joint `{}` has weights and no bone of the game to take them; give it one \
             (--bone \"{}=BONE\")",
            scene.joints[j].name, scene.joints[j].name
        )));
    }
    let mut source: Vec<Option<[f32; 3]>> = vec![None; skeleton.bones.len()];
    for (j, bone) in on.iter().enumerate() {
        if let Some(b) = *bone
            && source[b].is_none()
        {
            source[b] = Some(at[j]);
        }
    }
    let wants = match pose {
        Pose::Auto => mapping.foreign(),
        Pose::Fit => true,
        Pose::Keep => false,
    };
    let fit = if wants {
        match humanoid::facing(&skeleton, &source) {
            Ok(facing) => {
                let ground = ground(scene, &skeleton, &shares, facing.turn);
                Some(Fit::new(&skeleton, &source, facing, ground)?)
            }
            Err(e) if pose == Pose::Fit => return Err(e),
            Err(e) => {
                warnings.push(format!("the vertices are used where they are: {e}"));
                None
            }
        }
    } else {
        None
    };
    if let Some(fit) = &fit
        && fit.facing.swapped
    {
        warnings.push(
            "the toes of the file's skeleton point backwards: its left and right are swapped, \
             or its feet are given to the wrong bones"
                .into(),
        );
    }
    let game: Vec<[f32; 3]> = skeleton
        .bind_globals()
        .iter()
        .map(math::translation_of)
        .collect();
    let mut out = scene.clone();
    let mut dropped = 0;
    let loose = nearest_joints(scene);
    for (part, near) in out.parts.iter_mut().zip(loose) {
        if let Some(joint) = near {
            // A hat hung on a node: it has no weights of its own.
            let n = part.geometry.positions.len();
            part.geometry.skin = Some(vec![([joint, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]); n]);
            if objects::tag_of(&part.geometry.name).is_none() {
                warnings.push(format!(
                    "part `{}` has no bone weights: it moves with joint `{}`, the nearest",
                    part.name,
                    scene.joints[usize::from(joint)].name
                ));
            }
        }
        dropped += move_part(
            &mut part.geometry,
            &shares,
            fit.as_ref(),
            mapping.foreign().then_some((&skeleton, &game[..])),
        );
    }
    if dropped > 0 {
        warnings.push(format!(
            "{dropped} vertices would have more than 4 bones after folding; the 4 largest \
             weights are used"
        ));
    }
    // The bones of the game in place of the joints.
    out.joints = skeleton
        .bones
        .iter()
        .zip(skeleton.bind_locals())
        .map(|(b, local)| SceneJoint {
            name: b.display_name(),
            parent: b.parent,
            local,
            inverse_bind: b.inverse_bind,
        })
        .collect();
    out.joints_without_bind.clear();
    out.clips.clear();
    let report = RigReport {
        map: mapping.origin.id().to_owned(),
        name: if mapping.name.is_empty() {
            if mapping.foreign() {
                "bones given by hand".into()
            } else {
                "The Godfather II".into()
            }
        } else {
            mapping.name.clone()
        },
        joints: mapping.rows(&skeleton, &on, &shares, used),
        fitted: fit.is_some(),
        scale: fit.as_ref().map_or(1.0, |f| f.scale),
        turned: fit.as_ref().map_or(String::new(), |f| f.facing.text()),
    };
    Ok(Rigged {
        scene: out,
        report,
        skeleton,
        warnings,
    })
}

/// For every part without weights the joint of the weighted vertex nearest to
/// its middle.
fn nearest_joints(scene: &Scene) -> Vec<Option<u16>> {
    let mut points: Vec<([f32; 3], u16)> = Vec::new();
    for part in &scene.parts {
        let Some(skin) = &part.geometry.skin else {
            continue;
        };
        let step = skin.len().div_ceil(2000).max(1);
        for (at, (j, w)) in part.geometry.positions.iter().zip(skin).step_by(step) {
            let most = (0..4).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap_or(0);
            points.push((*at, j[most]));
        }
    }
    let middle = |g: &PartGeometry| -> [f32; 3] {
        let n = g.positions.len().max(1) as f32;
        [0, 1, 2].map(|k| g.positions.iter().map(|p| p[k]).sum::<f32>() / n)
    };
    scene
        .parts
        .iter()
        .map(|part| {
            if part.geometry.skin.is_some() {
                return None;
            }
            let at = middle(&part.geometry);
            let distance = |p: &[f32; 3]| -> f32 { (0..3).map(|k| (p[k] - at[k]).powi(2)).sum() };
            points
                .iter()
                .min_by(|a, b| distance(&a.0).total_cmp(&distance(&b.0)))
                .map(|p| p.1)
        })
        .collect()
}

/// The lowest point of the feet after the turn; of the whole model when none
/// of it is on the feet.
fn ground(
    scene: &Scene,
    skeleton: &Skeleton,
    shares: &[rigmap::Shares],
    turn: [f32; 4],
) -> Option<f32> {
    let feet: Vec<usize> = ["l_ankle", "r_ankle", "l_ball", "r_ball"]
        .iter()
        .filter_map(|n| {
            let hash = crate::hash::sdbm(n.as_bytes());
            skeleton.bones.iter().position(|b| b.hash == hash)
        })
        .collect();
    let of_feet: Vec<bool> = shares
        .iter()
        .map(|s| s.iter().any(|(b, _)| feet.contains(b)))
        .collect();
    let m = math::quat_matrix(turn);
    let low = scene
        .parts
        .iter()
        .filter_map(|p| Some((&p.geometry.positions, p.geometry.skin.as_ref()?)))
        .flat_map(|(at, skin)| at.iter().zip(skin))
        .filter(|(_, (j, w))| {
            (0..4).any(|k| w[k] > 0.5 && of_feet.get(usize::from(j[k])).copied() == Some(true))
        })
        .map(|(at, _)| math::point(&m, *at)[1])
        .fold(f32::INFINITY, f32::min);
    low.is_finite().then_some(low)
}

/// Moves the vertices of a part and gives them bones of the game. Returns how
/// many lost influences.
fn move_part(
    g: &mut PartGeometry,
    shares: &[rigmap::Shares],
    fit: Option<&Fit>,
    twist: Option<(&Skeleton, &[[f32; 3]])>,
) -> usize {
    let Some(skin) = &mut g.skin else {
        return 0;
    };
    let mut dropped = 0;
    let mut weights: Vec<(usize, f32)> = Vec::new();
    for (v, slot) in skin.iter_mut().enumerate() {
        let (joints, w) = *slot;
        weights.clear();
        for k in 0..4 {
            if w[k] <= 0.0 {
                continue;
            }
            for &(b, share) in shares.get(usize::from(joints[k])).into_iter().flatten() {
                match weights.iter_mut().find(|x| x.0 == b) {
                    Some(x) => x.1 += w[k] * share,
                    None => weights.push((b, w[k] * share)),
                }
            }
        }
        if let Some(m) = fit.and_then(|f| f.vertex(g.positions[v], &weights)) {
            move_vertex(&m, &mut g.positions, &mut g.normals, &mut g.tangents, v);
            for d in g.morphs.iter_mut().filter_map(|m| m.deltas.get_mut(v)) {
                *d = math::vector(&m, *d);
            }
        }
        if let Some((skeleton, game)) = twist {
            humanoid::spread_twist(skeleton, g.positions[v], &mut weights, game);
        }
        let mut influences: Vec<(u16, f32)> = weights.iter().map(|&(b, w)| (b as u16, w)).collect();
        let (four, lost) = top_four(&mut influences);
        dropped += usize::from(lost);
        if let Some(four) = four {
            *slot = four;
        }
    }
    dropped
}

fn move_vertex(
    m: &Mat4,
    positions: &mut [[f32; 3]],
    normals: &mut Option<Vec<[f32; 3]>>,
    tangents: &mut Option<Vec<[f32; 4]>>,
    v: usize,
) {
    positions[v] = math::point(m, positions[v]);
    if let Some(n) = normals.as_mut().and_then(|n| n.get_mut(v)) {
        *n = math::normal(m, *n);
    }
    if let Some(t) = tangents.as_mut().and_then(|t| t.get_mut(v)) {
        let d = math::normalize3(math::vector(m, [t[0], t[1], t[2]]));
        *t = [d[0], d[1], d[2], t[3]];
    }
}
