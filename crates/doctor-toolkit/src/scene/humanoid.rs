//! Bodies of other programs on the skeleton of the game.
//!
//! Two people differ in the pose they were bound in (arms out, arms down), in
//! height, in proportions and in the axes of the file. [`Fit`] measures that
//! from the places of the joints in the bind pose and serves both imports:
//!
//! - a **model** ([`Fit::vertex`]): every bone has a transform from the body
//!   of the file to the game's, and a vertex goes by the blend of those its
//!   weights name. Limbs are turned to the direction of the game's bone and
//!   stretched along it, so that the joints land on the joints: the game turns
//!   a bone about its own place, and its clips keep the game's lengths. The
//!   trunk is scaled in height and width only (where a spine joint sits is a
//!   convention, not anatomy), feet keep their soles on the ground, hands turn
//!   with their knuckles and the forearm takes the turn between elbow and hand
//!   along its length;
//! - an **animation** ([`Motion`]): every bone gets the turn of its joint
//!   from the bind pose, through the same alignment, so an arm points where
//!   the file's arm points whatever pose either was bound in. The hips move by
//!   the ratio of the leg lengths and the legs are then bent so that the
//!   ankles stand where the file has them.
//!
//! The human skeleton of the game has bones no other program has: the twist
//! of the upper arm and the forearm, and ten around the hips that push the
//! cloth. [`Motion`] moves them the way the game's own clips do; the numbers
//! are fitted to eleven locomotion clips of `globals_global`
//! (docs/model-formats.md §5.1).

use super::Scene;
use super::math;
use super::retarget::quarter_turns;
use super::rigmap::{self, BoneChoice};
use crate::hash::sdbm;
use crate::resource::anim::SourceAnimation;
use crate::resource::rcb::{Mat4, Skeleton};
use crate::{Error, Result};

type Quat = [f32; 4];
type Vec3 = [f32; 3];
type Xf = (Quat, Vec3);

const IDENTITY: Quat = [0.0, 0.0, 0.0, 1.0];
/// Twist of the upper arm, left and right (names unknown).
const UPPER_TWIST: [u32; 2] = [0x37E5_9739, 0x868B_07B3];
/// Half of the twist of the forearm.
const FORE_TWIST: [u32; 2] = [0x3E00_9A00, 0x0931_4806];
/// Around the hip, left and right: side, front, back, front side, back side.
const AROUND_HIP: [[u32; 5]; 2] = [
    [
        0x5601_CC22,
        0xF68D_3B50,
        0xF692_3C8B,
        0xE691_691F,
        0xE696_6A5A,
    ],
    [
        0x5601_CC28,
        0xF68D_3B56,
        0xF692_3C91,
        0xE691_6925,
        0xE696_6A60,
    ],
];

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul(a: Vec3, k: f32) -> Vec3 {
    a.map(|v| v * k)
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
fn len(a: Vec3) -> f32 {
    dot(a, a).sqrt()
}
/// The direction of a vector that has one.
fn unit(a: Vec3) -> Option<Vec3> {
    let l = len(a);
    (l > 1e-6 && l.is_finite()).then(|| mul(a, 1.0 / l))
}
fn middle(a: Vec3, b: Vec3) -> Vec3 {
    mul(add(a, b), 0.5)
}
fn qmul(a: Quat, b: Quat) -> Quat {
    math::quat_normalize(math::quat_mul(a, b))
}
fn inv(q: Quat) -> Quat {
    math::quat_conjugate(q)
}
fn turn(q: Quat, v: Vec3) -> Vec3 {
    let p = math::quat_mul(math::quat_mul(q, [v[0], v[1], v[2], 0.0]), inv(q));
    [p[0], p[1], p[2]]
}
fn about(axis: Vec3, angle: f32) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}
fn xmul(a: Xf, b: Xf) -> Xf {
    (qmul(a.0, b.0), add(a.1, turn(a.0, b.1)))
}
/// The shortest turn that takes direction `a` to `b`.
fn between(a: Vec3, b: Vec3) -> Quat {
    let c = dot(a, b);
    if c < -0.9999 {
        // Straight back: about any axis across.
        let side = if a[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        return about(
            unit(cross(a, side)).unwrap_or([0.0, 1.0, 0.0]),
            std::f32::consts::PI,
        );
    }
    let x = cross(a, b);
    math::quat_normalize([x[0], x[1], x[2], 1.0 + c])
}
/// The angle of `q` about the unit `axis` (its swing left out), −π…π.
fn twist(q: Quat, axis: Vec3) -> f32 {
    let q = if q[3] < 0.0 { q.map(|v| -v) } else { q };
    2.0 * dot([q[0], q[1], q[2]], axis).atan2(q[3])
}
/// Rotation of a frame with these axes (unit, across each other).
fn frame(x: Vec3, y: Vec3, z: Vec3) -> Quat {
    math::matrix_quat(&[
        x[0], x[1], x[2], 0.0, y[0], y[1], y[2], 0.0, z[0], z[1], z[2], 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
}
/// Rotation vector (axis times angle).
fn vector(q: Quat) -> Vec3 {
    let q = if q[3] < 0.0 { q.map(|v| -v) } else { q };
    let v = [q[0], q[1], q[2]];
    let s = len(v);
    if s < 1e-7 {
        return [0.0; 3];
    }
    mul(v, 2.0 * s.atan2(q[3]) / s)
}
fn of_vector(v: Vec3) -> Quat {
    unit(v).map_or(IDENTITY, |axis| about(axis, len(v)))
}

/// The bones of the human skeleton, by index.
struct Bones {
    root: Option<usize>,
    pelvis: usize,
    neck: Option<usize>,
    head: Option<usize>,
    /// Trunk between the hips and the neck, the pelvis included.
    trunk: Vec<usize>,
    /// Left, right.
    sides: [Side; 2],
}

#[derive(Default, Clone)]
struct Side {
    clavicle: Option<usize>,
    /// Shoulder, elbow, wrist.
    arm: [Option<usize>; 3],
    /// Hip, knee, ankle.
    leg: [Option<usize>; 3],
    ball: Option<usize>,
    /// Thumb, index, middle, ring, little; three bones each.
    fingers: [[Option<usize>; 3]; 5],
}

const FINGERS: [&str; 5] = ["thumb", "index", "finger", "ring", "pinky"];

impl Bones {
    fn of(skeleton: &Skeleton) -> Option<Self> {
        let find = |name: &str| {
            let hash = sdbm(name.as_bytes());
            skeleton.bones.iter().position(|b| b.hash == hash)
        };
        let side = |s: &str| Side {
            clavicle: find(&format!("{s}_clav")),
            arm: ["shoulder", "elbow", "wrist"].map(|n| find(&format!("{s}_{n}"))),
            leg: ["hip", "knee", "ankle"].map(|n| find(&format!("{s}_{n}"))),
            ball: find(&format!("{s}_ball")),
            fingers: FINGERS.map(|f| [1, 2, 3].map(|i| find(&format!("{s}_{f}{i}")))),
        };
        Some(Self {
            root: find("m_root"),
            pelvis: find("m_pelvis")?,
            neck: find("m_neck1"),
            head: find("m_neck2"),
            trunk: ["m_pelvis", "m_lumbar", "m_thoracic"]
                .iter()
                .filter_map(|n| find(n))
                .collect(),
            sides: [side("l"), side("r")],
        })
    }
}

/// Which way a body stands: the turn from the space of the file to the game's
/// (left +X, up +Y, forward +Z).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Facing {
    pub turn: Quat,
    /// The toes point backwards: left and right are swapped in the file.
    pub swapped: bool,
}

impl Facing {
    /// In words; empty for none.
    pub fn text(&self) -> String {
        let angle = len(vector(self.turn)).to_degrees();
        if angle < 0.5 {
            return String::new();
        }
        let axis = unit(vector(self.turn)).unwrap_or([0.0, 1.0, 0.0]);
        let named = [("x", 0), ("y", 1), ("z", 2)]
            .into_iter()
            .find(|&(_, k)| axis[k].abs() > 0.999);
        match named {
            Some((name, k)) => format!("turned {:.0}° about {name}", angle * axis[k].signum()),
            None => format!("turned {angle:.0}°"),
        }
    }
}

/// What a file must have to be fitted, for messages.
const NEEDS: &str = "both hips and the neck or the head";

/// Transforms of a forearm or a shin along its length.
#[derive(Debug, Clone, Copy)]
struct Along {
    origin: Vec3,
    axis: Vec3,
    length: f32,
    angle: f32,
}

/// See the module documentation.
pub struct Fit {
    pub facing: Facing,
    /// Size of the game's body against the file's.
    pub scale: f32,
    /// Per bone, from the space of the file to the game's.
    affine: Vec<Option<Mat4>>,
    along: Vec<Option<Along>>,
    /// Per bone, the turn from the file's bone to the game's in the bind pose
    /// (after [`Facing`]).
    aim: Vec<Quat>,
    /// Legs of the game against the file's.
    legs: f32,
    /// The joints of the file in the bind pose after [`Facing`].
    source: Vec<Option<Vec3>>,
    game: Vec<Vec3>,
}

/// Which way the body of `source` (place in the file per bone) stands.
pub fn facing(skeleton: &Skeleton, source: &[Option<Vec3>]) -> Result<Facing> {
    let missing = || {
        Error::InvalidArgument(format!(
            "the skeleton of the file lacks {NEEDS}, so it cannot be put into the pose of the \
             game; give the missing joints a bone, or keep the pose of the file"
        ))
    };
    let bones = Bones::of(skeleton).ok_or_else(missing)?;
    let at = |b: Option<usize>| b.and_then(|b| source[b]);
    let [left, right] = &bones.sides;
    let (Some(l), Some(r), Some(top)) = (
        at(left.leg[0]),
        at(right.leg[0]),
        at(bones.neck).or_else(|| at(bones.head)),
    ) else {
        return Err(missing());
    };
    let across = unit(sub(l, r)).ok_or_else(missing)?;
    let up = sub(top, middle(l, r));
    let up = unit(sub(up, mul(across, dot(up, across)))).ok_or_else(missing)?;
    let exact = inv(frame(across, up, cross(across, up)));
    // A file has its axes along those of the world: what is left is the pose.
    let (snapped, angle) = quarter_turns(exact);
    let turn_ = if angle < 25f32.to_radians() {
        snapped
    } else {
        exact
    };
    let toes: f32 = [left, right]
        .iter()
        .filter_map(|s| Some(turn(turn_, sub(at(s.ball)?, at(s.leg[2])?))[2]))
        .sum();
    Ok(Facing {
        turn: math::quat_normalize(turn_),
        swapped: toes < 0.0,
    })
}

/// Whether the nodes of a Mixamo or Unreal skeleton stand as in a reference
/// pose: the left side mirrors the right one, the legs are straight and the
/// arms nearly so. A frame of a clip hardly ever does.
pub fn stands(scene: &Scene) -> bool {
    let joints: Vec<(&str, Option<usize>)> = scene
        .joints
        .iter()
        .map(|j| (j.name.as_str(), j.parent))
        .collect();
    let Ok(Some(mapping)) = rigmap::resolve(&joints, &BoneChoice::default()) else {
        return false;
    };
    let mut world: Vec<Mat4> = Vec::with_capacity(joints.len());
    for joint in &scene.joints {
        world.push(match joint.parent.filter(|&p| p < world.len()) {
            Some(p) => math::multiply(&world[p], &joint.local),
            None => joint.local,
        });
    }
    let place = |name: &str| {
        let hash = sdbm(name.as_bytes());
        let j = mapping.bones.iter().position(|b| *b == Some(hash))?;
        Some(math::translation_of(&world[j]))
    };
    let limb = |names: [&str; 3]| -> Option<[Vec3; 3]> {
        Some([place(names[0])?, place(names[1])?, place(names[2])?])
    };
    let (Some(arm_l), Some(arm_r), Some(leg_l), Some(leg_r)) = (
        limb(["l_shoulder", "l_elbow", "l_wrist"]),
        limb(["r_shoulder", "r_elbow", "r_wrist"]),
        limb(["l_hip", "l_knee", "l_ankle"]),
        limb(["r_hip", "r_knee", "r_ankle"]),
    ) else {
        return false;
    };
    let Some(side) = unit(sub(leg_l[0], leg_r[0])) else {
        return false;
    };
    let centre = middle(leg_l[0], leg_r[0]);
    let size = len(sub(leg_l[2], leg_l[0]));
    let mirrored = |p: Vec3| sub(p, mul(side, 2.0 * dot(sub(p, centre), side)));
    let even = arm_l
        .iter()
        .chain(&leg_l)
        .zip(arm_r.iter().chain(&leg_r))
        .all(|(l, r)| len(sub(mirrored(*l), *r)) < size * 0.04);
    let straight = |limb: &[Vec3; 3], cos: f32| match (
        unit(sub(limb[1], limb[0])),
        unit(sub(limb[2], limb[1])),
    ) {
        (Some(a), Some(b)) => dot(a, b) > cos,
        _ => false,
    };
    // 15 degrees for the legs, 35 for the arms.
    even && [&leg_l, &leg_r].iter().all(|l| straight(l, 0.966))
        && [&arm_l, &arm_r].iter().all(|l| straight(l, 0.819))
}

/// `T(to) × A × (stretch by `along` in direction `d`, `across` elsewhere) × T(−from)`.
fn segment(to: Vec3, aim: Quat, d: Vec3, along: f32, across: f32, from: Vec3) -> Mat4 {
    let mut s = math::scaling([across; 3]);
    for c in 0..3 {
        for r in 0..3 {
            s[c * 4 + r] += (along - across) * d[r] * d[c];
        }
    }
    place(to, &math::multiply(&math::quat_matrix(aim), &s), from)
}

fn place(to: Vec3, linear: &Mat4, from: Vec3) -> Mat4 {
    math::multiply(
        &math::multiply(&math::translation(to), linear),
        &math::translation(mul(from, -1.0)),
    )
}

impl Fit {
    /// Measures the body whose joints are at `source` (place in the file per
    /// bone of `skeleton`, bind pose). `ground`: the lowest point of the feet
    /// after the turn, when the file has a mesh.
    pub fn new(
        skeleton: &Skeleton,
        source: &[Option<Vec3>],
        facing: Facing,
        ground: Option<f32>,
    ) -> Result<Self> {
        let bones = Bones::of(skeleton)
            .ok_or_else(|| Error::InvalidArgument("the skeleton is not a person's".into()))?;
        let n = skeleton.bones.len();
        let game: Vec<Vec3> = skeleton
            .bind_globals()
            .iter()
            .map(math::translation_of)
            .collect();
        let src: Vec<Option<Vec3>> = source
            .iter()
            .map(|p| p.map(|p| turn(facing.turn, p)))
            .collect();
        let s_at = |b: Option<usize>| b.and_then(|b| src[b]);
        let pair = |b: Option<usize>| Some((s_at(b)?, game[b?]));
        // Both sides at once: the middle of the hips, of the ankles.
        let both = |f: &dyn Fn(&Side) -> Option<usize>| -> Option<(Vec3, Vec3)> {
            let (a, b) = (pair(f(&bones.sides[0]))?, pair(f(&bones.sides[1]))?);
            Some((middle(a.0, b.0), middle(a.1, b.1)))
        };
        let missing = || Error::InvalidArgument(format!("the skeleton of the file lacks {NEEDS}"));
        let hips = both(&|s| s.leg[0]).ok_or_else(missing)?;
        let top = pair(bones.head)
            .or_else(|| pair(bones.neck))
            .ok_or_else(missing)?;
        let feet = both(&|s| s.leg[2]);
        let ratio = |a: (Vec3, Vec3), b: (Vec3, Vec3)| -> Option<f32> {
            let (s, g) = (a.0[1] - b.0[1], a.1[1] - b.1[1]);
            (s > 1e-6 && g > 1e-6).then_some(g / s)
        };
        let scale = feet
            .and_then(|f| ratio(top, f))
            .or_else(|| ratio(top, hips))
            .ok_or_else(|| {
                Error::InvalidArgument(
                    "the head of the file's skeleton is not above its hips: is the bind pose \
                     damaged?"
                        .into(),
                )
            })?;
        let legs = feet
            .and_then(|f| {
                let pelvis = pair(Some(bones.pelvis)).unwrap_or(hips);
                ratio(pelvis, f)
            })
            .unwrap_or(scale);
        let mut fit = Self {
            facing,
            scale,
            affine: vec![None; n],
            along: vec![None; n],
            aim: vec![IDENTITY; n],
            legs,
            source: src.clone(),
            game: game.clone(),
        };
        let limit = |k: f32, low: f32, high: f32| k.clamp(scale * low, scale * high);

        // The trunk.
        let height = pair(bones.neck)
            .and_then(|neck| ratio(neck, hips))
            .map_or(scale, |k| limit(k, 0.5, 2.0));
        let trunk = place(hips.1, &math::scaling([scale, height, scale]), hips.0);
        for &b in &bones.trunk {
            fit.affine[b] = Some(trunk);
        }
        if let (Some(neck), Some(b)) = (pair(bones.neck), bones.neck) {
            let k = pair(bones.head)
                .and_then(|head| ratio(head, neck))
                .map_or(scale, |k| limit(k, 0.5, 2.0));
            fit.affine[b] = Some(place(neck.1, &math::scaling([scale, k, scale]), neck.0));
        }
        if let (Some(head), Some(b)) = (pair(bones.head), bones.head) {
            fit.affine[b] = Some(place(head.1, &math::scaling([scale; 3]), head.0));
        }

        for side in &bones.sides {
            // The shoulder blade moves with the trunk, up to where the arm is.
            if let (Some(b), Some((s, g))) = (side.clavicle, pair(side.arm[0])) {
                fit.affine[b] = Some(place(g, &math::scaling([scale, height, scale]), s));
            }
            fit.limb(&side.arm, IDENTITY);
            let hand = fit.hand(side);
            fit.limb(&side.leg, IDENTITY);
            fit.foot(side, ground);
            if let Some(size) = hand {
                fit.fingers(side, size);
            }
            for chain in [&side.arm, &side.leg] {
                fit.twist_along(chain);
            }
        }
        // A bone without a joint in the file goes with the one above it.
        for b in 0..n {
            if fit.affine[b].is_none() {
                let above = skeleton.bones[b].parent.filter(|&p| p < b);
                fit.affine[b] = above.and_then(|p| fit.affine[p]).or(Some(trunk));
            }
        }
        // To the space of the file.
        let turned = math::quat_matrix(facing.turn);
        for m in fit.affine.iter_mut().flatten() {
            *m = math::multiply(m, &turned);
        }
        Ok(fit)
    }

    fn pair(&self, b: Option<usize>) -> Option<(usize, Vec3, Vec3)> {
        let b = b?;
        Some((b, self.source[b]?, self.game[b]))
    }

    /// The bones of an arm or a leg but for its end; the turn is carried on
    /// from bone to bone.
    fn limb(&mut self, chain: &[Option<usize>; 3], mut aim: Quat) {
        for i in 0..2 {
            let (Some((b, s, g)), Some((_, s1, g1))) =
                (self.pair(chain[i]), self.pair(chain[i + 1]))
            else {
                continue;
            };
            let (Some(from), Some(to)) = (unit(sub(s1, s)), unit(sub(g1, g))) else {
                continue;
            };
            aim = qmul(between(turn(aim, from), to), aim);
            let along =
                (len(sub(g1, g)) / len(sub(s1, s))).clamp(self.scale * 0.25, self.scale * 4.0);
            self.aim[b] = aim;
            self.affine[b] = Some(segment(g, aim, from, along, self.scale, s));
        }
    }

    /// The hand turns with its knuckles; returns its size against the file's.
    fn hand(&mut self, side: &Side) -> Option<f32> {
        let (b, s, g) = self.pair(side.arm[2])?;
        let carried = side.arm[1].map_or(IDENTITY, |e| self.aim[e]);
        // Index to little finger: the thumb stands apart.
        let knuckles: Vec<(Vec3, Vec3)> = side.fingers[1..]
            .iter()
            .filter_map(|f| self.pair(f[0]))
            .map(|(_, a, b)| (sub(a, s), sub(b, g)))
            .collect();
        let mean = |f: &dyn Fn(&(Vec3, Vec3)) -> Vec3| {
            mul(
                knuckles.iter().fold([0.0; 3], |a, k| add(a, f(k))),
                1.0 / knuckles.len().max(1) as f32,
            )
        };
        let (from, to) = (mean(&|k| k.0), mean(&|k| k.1));
        let mut aim = carried;
        let mut size = self.scale;
        if let (Some(d), Some(e)) = (unit(from), unit(to)) {
            size = (len(to) / len(from)).clamp(self.scale * 0.6, self.scale * 1.6);
            let palm = |along: Vec3, across: Vec3| -> Option<Quat> {
                let y = unit(sub(across, mul(along, dot(across, along))))?;
                Some(frame(along, y, cross(along, y)))
            };
            let across = |f: &dyn Fn(&(Vec3, Vec3)) -> Vec3| match knuckles.as_slice() {
                [first, .., last] => sub(f(first), f(last)),
                _ => [0.0; 3],
            };
            aim = match (palm(d, across(&|k| k.0)), palm(e, across(&|k| k.1))) {
                (Some(a), Some(b)) => qmul(b, inv(a)),
                _ => qmul(between(turn(carried, d), e), carried),
            };
        }
        self.aim[b] = aim;
        self.affine[b] = Some(segment(g, aim, [1.0, 0.0, 0.0], size, size, s));
        Some(size)
    }

    fn fingers(&mut self, side: &Side, size: f32) {
        let hand = side.arm[2].map_or(IDENTITY, |w| self.aim[w]);
        for finger in &side.fingers {
            let (mut aim, mut along) = (hand, size);
            for i in 0..3 {
                let Some((b, s, g)) = self.pair(finger[i]) else {
                    continue;
                };
                let next = finger.get(i + 1).and_then(|n| self.pair(*n));
                let mut from = [1.0, 0.0, 0.0];
                if let Some((_, s1, g1)) = next
                    && let (Some(d), Some(e)) = (unit(sub(s1, s)), unit(sub(g1, g)))
                {
                    aim = qmul(between(turn(aim, d), e), aim);
                    along = (len(sub(g1, g)) / len(sub(s1, s))).clamp(size * 0.5, size * 2.0);
                    from = d;
                } else if let Some((_, s0, _)) = i.checked_sub(1).and_then(|p| self.pair(finger[p]))
                {
                    from = unit(sub(s, s0)).unwrap_or(from);
                }
                self.aim[b] = aim;
                self.affine[b] = Some(segment(g, aim, from, along, size, s));
            }
        }
    }

    /// A foot turns about the vertical only: its sole stays flat, and on the
    /// ground.
    fn foot(&mut self, side: &Side, ground: Option<f32>) {
        let Some((b, s, g)) = self.pair(side.leg[2]) else {
            return;
        };
        let flat = |v: Vec3| [v[0], 0.0, v[2]];
        let ball = self.pair(side.ball);
        let ways = ball.and_then(|(_, s1, g1)| {
            let (a, b) = (flat(sub(s1, s)), flat(sub(g1, g)));
            Some((unit(a)?, unit(b)?, len(b) / len(a)))
        });
        let mut linear = math::scaling([self.scale; 3]);
        if let Some(ground) = ground.filter(|y| s[1] - y > 1e-6 && g[1] > 1e-6) {
            linear[5] = (g[1] / (s[1] - ground)).clamp(self.scale * 0.4, self.scale * 2.5);
        }
        if let Some((from, to, k)) = ways {
            let aim = between(from, to);
            let k = k.clamp(self.scale * 0.7, self.scale * 1.4) - self.scale;
            for c in 0..3 {
                for r in 0..3 {
                    linear[c * 4 + r] += k * from[r] * from[c];
                }
            }
            linear = math::multiply(&math::quat_matrix(aim), &linear);
            self.aim[b] = aim;
        }
        let m = place(g, &linear, s);
        self.affine[b] = Some(m);
        if let Some((toe, ..)) = ball {
            self.affine[toe] = Some(m);
            self.aim[toe] = self.aim[b];
        }
    }

    /// The turn between the last long bone and the hand (the foot) goes along
    /// the bone instead of all at the joint.
    fn twist_along(&mut self, chain: &[Option<usize>; 3]) {
        let (Some((b, _, g)), Some((end, _, g1))) = (self.pair(chain[1]), self.pair(chain[2]))
        else {
            return;
        };
        let Some(axis) = unit(sub(g1, g)) else { return };
        let angle = twist(qmul(self.aim[end], inv(self.aim[b])), axis);
        if angle.abs() > 0.02 {
            self.along[b] = Some(Along {
                origin: g,
                axis,
                length: len(sub(g1, g)),
                angle,
            });
        }
    }

    /// The transform of a vertex at `at` with these bones and weights.
    pub fn vertex(&self, at: Vec3, weights: &[(usize, f32)]) -> Option<Mat4> {
        let mut out = [0f32; 16];
        let mut sum = 0.0;
        for &(b, w) in weights {
            let Some(mut m) = self.affine.get(b).copied().flatten() else {
                continue;
            };
            if let Some(a) = &self.along[b] {
                let t = dot(sub(math::point(&m, at), a.origin), a.axis) / a.length;
                let turned = math::quat_matrix(about(a.axis, a.angle * t.clamp(0.0, 1.0)));
                m = math::multiply(&place(a.origin, &turned, a.origin), &m);
            }
            for (o, v) in out.iter_mut().zip(m) {
                *o += w * v;
            }
            sum += w;
        }
        (sum > 1e-6).then(|| out.map(|v| v / sum))
    }
}

/// Hands weights of the arm to the twist bones of the game along it, as the
/// game's own clothes have them: the clips turn the upper arm there, and an
/// arm without would be wrung at the elbow. `at` is the place in the game.
pub fn spread_twist(skeleton: &Skeleton, at: Vec3, weights: &mut Vec<(usize, f32)>, game: &[Vec3]) {
    let find = |hash: u32| skeleton.bones.iter().position(|b| b.hash == hash);
    let named = |name: &str| find(sdbm(name.as_bytes()));
    for (side, s) in ["l", "r"].into_iter().enumerate() {
        let [Some(shoulder), Some(elbow), Some(wrist)] =
            ["shoulder", "elbow", "wrist"].map(|n| named(&format!("{s}_{n}")))
        else {
            continue;
        };
        let along = |a: usize, b: usize| -> f32 {
            let d = sub(game[b], game[a]);
            (dot(sub(at, game[a]), d) / dot(d, d).max(1e-9)).clamp(0.0, 1.0)
        };
        for i in 0..weights.len() {
            let (bone, w) = weights[i];
            if bone == shoulder
                && let Some(turned) = find(UPPER_TWIST[side])
            {
                let t = along(shoulder, elbow);
                weights[i].1 = w * (1.0 - t);
                weights.push((turned, w * t));
            } else if bone == elbow
                && let (Some(half), Some(full)) =
                    (find(FORE_TWIST[side]), named(&format!("{s}_elbowtwist")))
            {
                let t = along(elbow, wrist) * 2.0;
                weights[i].1 = w * (1.0 - t).max(0.0);
                weights.push((half, w * if t < 1.0 { t } else { 2.0 - t }));
                weights.push((full, w * (t - 1.0).max(0.0)));
            }
        }
    }
    weights.retain(|w| w.1 > 0.0);
}

/// What carries a character through the world in a clip.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Travel {
    /// The hips, as in the file.
    #[default]
    Hips,
    /// The root bone, evenly from the start to the end (a clip that loops):
    /// the hips keep their sway.
    Even,
    /// The root bone, under the hips.
    Under,
}

/// An animation of another program on the skeleton of the game.
pub struct Motion<'a> {
    pub source: &'a SourceAnimation,
    pub skeleton: &'a Skeleton,
    /// Joint per bone.
    pub joint_of: &'a [Option<usize>],
    pub fit: &'a Fit,
    pub travel: Travel,
    /// Local transforms of the bones no joint drives; the bind pose without.
    pub hold: Option<&'a [Xf]>,
}

impl Motion<'_> {
    /// Offsets of the file against the game's: the ratio of the legs.
    pub fn legs(&self) -> f32 {
        self.fit.legs
    }

    /// The local transform of every bone, frame by frame.
    pub fn frames(&self) -> Vec<Vec<Xf>> {
        let skeleton = self.skeleton;
        let n = skeleton.bones.len();
        let bones = Bones::of(skeleton).expect("a Fit is of a person");
        let parents: Vec<Option<usize>> = skeleton
            .bones
            .iter()
            .enumerate()
            .map(|(b, bone)| bone.parent.filter(|&p| p < b))
            .collect();
        let xf = |m: &Mat4| {
            let (t, r, _) = math::decompose(m);
            (r, t)
        };
        let bind: Vec<Xf> = skeleton.bind_locals().iter().map(xf).collect();
        let rest: Vec<Xf> = skeleton.bind_globals().iter().map(xf).collect();
        let hold = self.hold.unwrap_or(&bind);
        let joints = &self.source.joints;
        let chain = |local: &dyn Fn(usize) -> Xf| -> Vec<Xf> {
            let mut out: Vec<Xf> = Vec::with_capacity(joints.len());
            for (j, joint) in joints.iter().enumerate() {
                let own = local(j);
                out.push(match joint.parent.filter(|&p| p < j) {
                    Some(p) => xmul(out[p], own),
                    None => own,
                });
            }
            out
        };
        let was = chain(&|j| {
            (
                math::quat_normalize(joints[j].rest_rotation),
                joints[j].rest_translation,
            )
        });
        let turned = self.fit.facing.turn;
        let k = self.fit.legs;
        let count = self.source.frames.max(1);
        let world_of = |f: usize| {
            chain(&|j| {
                let joint = &joints[j];
                let at =
                    |v: &Option<Vec<Vec3>>| v.as_ref().and_then(|v| v.get(f).or(v.last())).copied();
                let r = joint
                    .rotations
                    .as_ref()
                    .and_then(|v| v.get(f).or(v.last()))
                    .copied()
                    .unwrap_or(joint.rest_rotation);
                (
                    math::quat_normalize(r),
                    at(&joint.translations).unwrap_or(joint.rest_translation),
                )
            })
        };
        let moved = |now: &[Xf], j: usize| mul(turn(turned, sub(now[j].1, was[j].1)), k);
        let flat = |v: Vec3| [v[0], 0.0, v[2]];
        let carrier = self.joint_of[bones.pelvis];
        // The root joint of the file, when it does the travelling itself.
        let travels = |j: usize| {
            let (a, b) = (world_of(0)[j].1, world_of(count - 1)[j].1);
            len(sub(a, b)) * k > 0.02
        };
        let root = bones
            .root
            .filter(|&r| !self.joint_of[r].is_some_and(travels));
        let way: Vec<Vec3> = match (self.travel, carrier, root) {
            (Travel::Hips, ..) | (_, None, _) | (_, _, None) => Vec::new(),
            (travel, Some(j), Some(_)) => {
                let path: Vec<Vec3> = (0..count).map(|f| flat(moved(&world_of(f), j))).collect();
                let (first, last) = (path[0], path[count - 1]);
                match travel {
                    Travel::Even => (0..count)
                        .map(|f| {
                            let t = f as f32 / (count - 1).max(1) as f32;
                            mul(sub(last, first), t)
                        })
                        .collect(),
                    _ => path.iter().map(|p| sub(*p, first)).collect(),
                }
            }
        };
        let hips_at = self.fit.source[bones.pelvis].unwrap_or([0.0; 3]);
        (0..count)
            .map(|f| {
                let now = world_of(f);
                let mut world: Vec<Xf> = Vec::with_capacity(n);
                for b in 0..n {
                    let above = parents[b].map(|p| world[p]);
                    let on = |local: Xf| above.map_or(local, |a| xmul(a, local));
                    let w = match self.joint_of[b] {
                        Some(j) => {
                            let delta = math::quat_mul(now[j].0, inv(was[j].0));
                            let delta = qmul(qmul(turned, delta), inv(turned));
                            let r = qmul(qmul(delta, inv(self.fit.aim[b])), rest[b].0);
                            let t = if b == bones.pelvis || Some(b) == bones.root {
                                let way = way.get(f).filter(|_| Some(b) == bones.root);
                                add(add(rest[b].1, moved(&now, j)), *way.unwrap_or(&[0.0; 3]))
                            } else {
                                on(bind[b]).1
                            };
                            (r, t)
                        }
                        None if Some(b) == bones.root => {
                            let way = way.get(f).copied().unwrap_or_default();
                            (rest[b].0, add(rest[b].1, way))
                        }
                        None => on(hold[b]),
                    };
                    world.push(w);
                }
                for side in &bones.sides {
                    self.stand(side, &now, &was, hips_at, &mut world);
                }
                // Bones below a knee or an ankle that moved.
                let mut out: Vec<Xf> = Vec::with_capacity(n);
                for b in 0..n {
                    let local = match parents[b] {
                        Some(p) => {
                            let i = (inv(world[p].0), world[p].1);
                            (qmul(i.0, world[b].0), turn(i.0, sub(world[b].1, i.1)))
                        }
                        None => world[b],
                    };
                    let free = self.joint_of[b].is_none();
                    out.push(if free && Some(b) != bones.root {
                        hold[b]
                    } else if b == bones.pelvis || Some(b) == bones.root {
                        local
                    } else {
                        (local.0, bind[b].1)
                    });
                }
                self.twists(&bones, &bind, &mut out);
                out
            })
            .collect()
    }

    /// Bends the leg so that the ankle is where the file has it.
    fn stand(&self, side: &Side, now: &[Xf], was: &[Xf], hips_at: Vec3, world: &mut [Xf]) {
        let [Some(hip), Some(knee), Some(ankle)] = side.leg else {
            return;
        };
        if self.joint_of[hip].is_none() || self.joint_of[knee].is_none() {
            return;
        }
        let Some(j) = self.joint_of[ankle] else {
            return;
        };
        let k = self.fit.legs;
        let turned = self.fit.facing.turn;
        let bones = &self.fit.game;
        let Some(pelvis) = Bones::of(self.skeleton).map(|b| b.pelvis) else {
            return;
        };
        let (at, before) = (turn(turned, now[j].1), turn(turned, was[j].1));
        let target = [
            bones[pelvis][0] + (at[0] - hips_at[0]) * k,
            bones[ankle][1] + (at[1] - before[1]) * k,
            bones[pelvis][2] + (at[2] - hips_at[2]) * k,
        ];
        let start = world[hip].1;
        let (a, b) = (
            len(sub(bones[knee], bones[hip])),
            len(sub(bones[ankle], bones[knee])),
        );
        let knee_now = add(
            start,
            turn(
                world[hip].0,
                turn(inv(self.rest(hip)), sub(bones[knee], bones[hip])),
            ),
        );
        let ankle_now = add(
            knee_now,
            turn(
                world[knee].0,
                turn(inv(self.rest(knee)), sub(bones[ankle], bones[knee])),
            ),
        );
        let Some(way) = unit(sub(target, start)) else {
            return;
        };
        let reach = len(sub(target, start)).clamp((a - b).abs() + 1e-4, (a + b) * 0.9995);
        // Where the knee points, by the turns of the file.
        let out = sub(knee_now, start);
        let bend = sub(out, mul(way, dot(out, way)));
        let ahead = turn(world[hip].0, turn(inv(self.rest(hip)), [0.0, 0.0, 1.0]));
        let ahead = sub(ahead, mul(way, dot(ahead, way)));
        let Some(bend) = (if len(bend) > a * 0.02 {
            unit(bend)
        } else {
            unit(ahead)
        }) else {
            return;
        };
        let along = (a * a + reach * reach - b * b) / (2.0 * reach);
        let off = (a * a - along * along).max(0.0).sqrt();
        let new_knee = add(start, add(mul(way, along), mul(bend, off)));
        let new_ankle = add(start, mul(way, reach));
        let (Some(o1), Some(n1), Some(o2), Some(n2)) = (
            unit(sub(knee_now, start)),
            unit(sub(new_knee, start)),
            unit(sub(ankle_now, knee_now)),
            unit(sub(new_ankle, new_knee)),
        ) else {
            return;
        };
        world[hip].0 = qmul(between(o1, n1), world[hip].0);
        world[knee] = (qmul(between(o2, n2), world[knee].0), new_knee);
        world[ankle].1 = new_ankle;
    }

    /// Orientation of a bone in the bind pose.
    fn rest(&self, b: usize) -> Quat {
        math::matrix_quat(&math::invert(&self.skeleton.bones[b].inverse_bind))
    }

    /// The bones of the game no other skeleton has (module documentation).
    fn twists(&self, bones: &Bones, bind: &[Xf], out: &mut [Xf]) {
        let free = |hash: u32| {
            self.skeleton
                .bones
                .iter()
                .position(|b| b.hash == hash)
                .filter(|&b| self.joint_of[b].is_none())
        };
        const X: Vec3 = [1.0, 0.0, 0.0];
        for (i, side) in bones.sides.iter().enumerate() {
            if let [Some(shoulder), Some(elbow), Some(wrist)] = side.arm {
                // The upper arm hands its twist to the elbow and the twist bone.
                if let Some(helper) = free(UPPER_TWIST[i])
                    && self.joint_of[shoulder].is_some()
                {
                    let delta = qmul(inv(bind[shoulder].0), out[shoulder].0);
                    let t = about(X, twist(delta, X));
                    out[shoulder].0 = qmul(out[shoulder].0, inv(t));
                    out[elbow].0 = qmul(t, out[elbow].0);
                    out[helper].0 = qmul(t, bind[helper].0);
                }
                let last = free(sdbm(if i == 0 {
                    b"l_elbowtwist"
                } else {
                    b"r_elbowtwist"
                }));
                if let Some(last) = last
                    && self.joint_of[wrist].is_some()
                    && self.skeleton.bones[wrist].parent == Some(last)
                {
                    // Over the twist bone, held so far.
                    let whole = qmul(out[last].0, out[wrist].0);
                    let still = qmul(bind[last].0, bind[wrist].0);
                    let angle = twist(qmul(whole, inv(still)), X);
                    out[last].0 = qmul(about(X, angle), bind[last].0);
                    out[wrist].0 = qmul(inv(out[last].0), whole);
                    if let Some(half) = free(FORE_TWIST[i]) {
                        out[half].0 = qmul(about(X, angle * 0.5), bind[half].0);
                    }
                }
            }
            let Some(hip) = side.leg[0].filter(|&h| self.joint_of[h].is_some()) else {
                continue;
            };
            // Mirrored for the left side: x flexes, y turns, z spreads.
            let m = if i == 0 { -1.0 } else { 1.0 };
            let v = vector(qmul(out[hip].0, inv(bind[hip].0)));
            let (up, back, z) = (v[0].min(0.0), v[0].max(0.0), v[2] * m);
            let turns: [Vec3; 5] = [
                [0.23 * up + 0.36 * back, 0.0, 0.94 * z],
                [1.3 * up + 0.14 * back, 0.0, 0.0],
                [back, 0.0, 0.0],
                [0.58 * up + 0.3 * back + 0.53 * z, 0.0, 0.62 * up + 0.6 * z],
                [0.46 * back - 0.2 * z, 0.0, -0.37 * back + 0.27 * z],
            ];
            for (hash, t) in AROUND_HIP[i].into_iter().zip(turns) {
                if let Some(b) = free(hash) {
                    let q = of_vector([t[0], t[1], t[2] * m]);
                    out[b].0 = qmul(q, bind[b].0);
                }
            }
        }
    }
}
