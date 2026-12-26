//! People on skeletons of other programs, built from numbers: a body of tubes
//! and boxes with the joint names of Mixamo or of an Unreal Engine mannequin,
//! in any pose, height, unit and axes, and a walk for it. No file of either
//! program was used: names are the well-known ones, proportions are of an
//! ordinary person.

use crate::resource::anim::{SourceAnimation, SourceJoint};
use crate::resource::mesh_build::PartGeometry;
use crate::resource::rcb::{Bone, Skeleton};
use crate::scene::{JointTrack, Scene, SceneClip, SceneJoint, SceneMaterial, ScenePart, math};

type Quat = [f32; 4];
type Vec3 = [f32; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mixamo,
    Ue4,
    Ue5,
}

/// A person to build.
#[derive(Debug, Clone)]
pub struct Person {
    pub kind: Kind,
    /// Metres.
    pub height: f32,
    /// How far the arms hang from level, degrees: 0 is a T-pose.
    pub arms: f32,
    /// Length of the legs against an ordinary person's.
    pub legs: f32,
    /// Units of the file in a metre.
    pub unit: f32,
    /// From Y up, looking along +Z, to the axes of the file.
    pub axes: Quat,
    /// Before every joint name (`mixamorig:`).
    pub prefix: String,
}

impl Person {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            height: 1.8,
            arms: if kind == Kind::Mixamo { 0.0 } else { 45.0 },
            legs: 1.0,
            unit: 1.0,
            axes: [0.0, 0.0, 0.0, 1.0],
            prefix: if kind == Kind::Mixamo {
                "mixamorig:".into()
            } else {
                String::new()
            },
        }
    }
}

/// A joint before the pose of the arms: part of the body, place for a person
/// of 1.8 m standing with level arms.
struct Joint {
    name: String,
    parent: Option<usize>,
    at: Vec3,
    /// Where the bone points; its local axis lies along.
    along: Vec3,
    /// 1 left, −1 right, 0 middle; and whether it is of the arm.
    arm: f32,
}

const FINGERS: [(&str, &str, f32, f32); 4] = [
    // Mixamo, Unreal, across the palm, length.
    ("Index", "index", 0.030, 0.090),
    ("Middle", "middle", 0.008, 0.098),
    ("Ring", "ring", -0.014, 0.090),
    ("Pinky", "pinky", -0.034, 0.072),
];

/// Heights of the legs, stretched by `k`: what is above goes up.
fn leg(y: f32, k: f32) -> f32 {
    let (ankle, hip) = (0.09, 0.93);
    if y <= ankle {
        y
    } else if y <= hip {
        ankle + (y - ankle) * k
    } else {
        y + (hip - ankle) * (k - 1.0)
    }
}

fn joints(p: &Person) -> Vec<Joint> {
    let mut out: Vec<Joint> = Vec::new();
    let mut put = |name: String, parent: Option<&str>, at: Vec3, along: Vec3, arm: f32| {
        let parent = parent.map(|n| {
            out.iter()
                .position(|j: &Joint| j.name == n)
                .expect("the parent joint")
        });
        out.push(Joint {
            name,
            parent,
            at,
            along,
            arm,
        });
    };
    const UP: Vec3 = [0.0, 1.0, 0.0];
    let mixamo = p.kind == Kind::Mixamo;
    let spine: &[(&str, f32)] = match p.kind {
        Kind::Mixamo => &[
            ("Hips", 0.99),
            ("Spine", 1.09),
            ("Spine1", 1.20),
            ("Spine2", 1.32),
            ("Neck", 1.50),
            ("Head", 1.59),
            ("HeadTop_End", 1.80),
        ],
        Kind::Ue4 => &[
            ("pelvis", 0.97),
            ("spine_01", 1.07),
            ("spine_02", 1.19),
            ("spine_03", 1.32),
            ("neck_01", 1.50),
            ("head", 1.60),
        ],
        Kind::Ue5 => &[
            ("pelvis", 0.97),
            ("spine_01", 1.00),
            ("spine_02", 1.08),
            ("spine_03", 1.17),
            ("spine_04", 1.25),
            ("spine_05", 1.36),
            ("neck_01", 1.50),
            ("neck_02", 1.55),
            ("head", 1.60),
        ],
    };
    if !mixamo {
        put("root".into(), None, [0.0; 3], UP, 0.0);
    }
    let mut above = (!mixamo).then_some("root");
    for (name, y) in spine {
        put((*name).into(), above, [0.0, *y, 0.0], UP, 0.0);
        above = Some(name);
    }
    if mixamo {
        for (side, x) in [("Left", 0.03), ("Right", -0.03)] {
            put(format!("{side}Eye"), Some("Head"), [x, 1.67, 0.09], UP, 0.0);
        }
    }
    let (hips, chest) = match p.kind {
        Kind::Mixamo => ("Hips", "Spine2"),
        Kind::Ue4 => ("pelvis", "spine_03"),
        Kind::Ue5 => ("pelvis", "spine_05"),
    };
    for (side, s, m) in [("Left", "l", 1.0f32), ("Right", "r", -1.0)] {
        let n = |mix: &str, ue: &str| {
            if mixamo {
                format!("{side}{mix}")
            } else {
                format!("{ue}_{s}")
            }
        };
        let out_ = [m, 0.0, 0.0];
        let (clav, upper, fore, hand) = (
            n("Shoulder", "clavicle"),
            n("Arm", "upperarm"),
            n("ForeArm", "lowerarm"),
            n("Hand", "hand"),
        );
        put(clav.clone(), Some(chest), [0.03 * m, 1.45, 0.0], out_, 0.0);
        put(upper.clone(), Some(&clav), [0.18 * m, 1.45, -0.01], out_, m);
        put(fore.clone(), Some(&upper), [0.46 * m, 1.45, -0.01], out_, m);
        put(hand.clone(), Some(&fore), [0.72 * m, 1.45, -0.01], out_, m);
        if !mixamo {
            put(
                format!("upperarm_twist_01_{s}"),
                Some(&upper),
                [0.32 * m, 1.45, -0.01],
                out_,
                m,
            );
            put(
                format!("lowerarm_twist_01_{s}"),
                Some(&fore),
                [0.60 * m, 1.45, -0.01],
                out_,
                m,
            );
        }
        for (mix, ue, z, long) in FINGERS {
            let mut above = hand.clone();
            if p.kind == Kind::Ue5 {
                let name = format!("{ue}_metacarpal_{s}");
                put(
                    name.clone(),
                    Some(&above),
                    [0.75 * m, 1.45, z - 0.01],
                    out_,
                    m,
                );
                above = name;
            }
            for i in 1..=3 {
                let name = if mixamo {
                    format!("{side}Hand{mix}{i}")
                } else {
                    format!("{ue}_{i:02}_{s}")
                };
                let x = 0.81 + long * [0.0, 0.42, 0.72][i - 1];
                put(name.clone(), Some(&above), [x * m, 1.45, z - 0.01], out_, m);
                above = name;
            }
        }
        let mut above = hand.clone();
        for i in 1..=3 {
            let name = if mixamo {
                format!("{side}HandThumb{i}")
            } else {
                format!("thumb_{i:02}_{s}")
            };
            let t = [0.0, 0.035, 0.065][i - 1];
            let at = [(0.745 + t * 0.7) * m, 1.44, 0.025 + t * 0.7];
            put(name.clone(), Some(&above), at, [0.707 * m, 0.0, 0.707], m);
            above = name;
        }
        let down = [0.0, -1.0, 0.0];
        let (thigh, calf, foot, ball) = (
            n("UpLeg", "thigh"),
            n("Leg", "calf"),
            n("Foot", "foot"),
            n("ToeBase", "ball"),
        );
        put(thigh.clone(), Some(hips), [0.095 * m, 0.93, 0.0], down, 0.0);
        put(
            calf.clone(),
            Some(&thigh),
            [0.095 * m, 0.50, 0.01],
            down,
            0.0,
        );
        put(
            foot.clone(),
            Some(&calf),
            [0.095 * m, 0.09, -0.02],
            down,
            0.0,
        );
        put(
            ball.clone(),
            Some(&foot),
            [0.105 * m, 0.02, 0.11],
            [0.0, 0.0, 1.0],
            0.0,
        );
        if mixamo {
            let end = [0.105 * m, 0.02, 0.19];
            put(
                format!("{side}Toe_End"),
                Some(&ball),
                end,
                [0.0, 0.0, 1.0],
                0.0,
            );
        } else {
            put(
                format!("thigh_twist_01_{s}"),
                Some(&thigh),
                [0.095 * m, 0.72, 0.0],
                down,
                0.0,
            );
            put(
                format!("calf_twist_01_{s}"),
                Some(&calf),
                [0.095 * m, 0.30, -0.01],
                down,
                0.0,
            );
        }
    }
    if !mixamo {
        put("ik_foot_root".into(), Some("root"), [0.0; 3], UP, 0.0);
        put("ik_hand_root".into(), Some("root"), [0.0; 3], UP, 0.0);
    }
    for j in &mut out {
        j.at[1] = leg(j.at[1], p.legs);
    }
    out
}

/// The orientation of a joint whose bone points along `d`: the program's own
/// axis lies along it.
fn oriented(kind: Kind, d: Vec3, right: bool) -> Quat {
    let axis: Vec3 = match kind {
        Kind::Mixamo => [0.0, 1.0, 0.0],
        // The mannequin's right side is mirrored: its bones point backwards.
        _ if right => [-1.0, 0.0, 0.0],
        _ => [1.0, 0.0, 0.0],
    };
    between(axis, d)
}

fn between(a: Vec3, b: Vec3) -> Quat {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    if dot < -0.999 {
        return if a[0].abs() < 0.5 {
            [1.0, 0.0, 0.0, 0.0]
        } else {
            [0.0, 0.0, 1.0, 0.0]
        };
    }
    math::quat_normalize([
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
        1.0 + dot,
    ])
}

fn turn(q: Quat, v: Vec3) -> Vec3 {
    math::vector(&math::quat_matrix(q), v)
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

const SHOULDER: Vec3 = [0.18, 1.45, -0.01];

impl Person {
    /// From the numbers above to the pose of the arms.
    fn hang(&self, arm: f32) -> (Quat, Vec3) {
        let q = math::axis_quat(2, -self.arms.to_radians() * arm);
        let mut pivot = SHOULDER;
        pivot[0] *= arm;
        pivot[1] = leg(pivot[1], self.legs);
        (q, pivot)
    }

    fn posed(&self, arm: f32, v: Vec3) -> Vec3 {
        if arm == 0.0 {
            return v;
        }
        let (q, pivot) = self.hang(arm);
        add(pivot, turn(q, sub(v, pivot)))
    }

    /// From metres of an ordinary person to the file.
    fn file(&self, v: Vec3) -> Vec3 {
        let k = self.height / 1.8 * self.unit;
        turn(self.axes, v.map(|x| x * k))
    }

    /// Name, parent, place and orientation in the file of every joint.
    pub fn skeleton(&self) -> Vec<(String, Option<usize>, Vec3, Quat)> {
        joints(self)
            .iter()
            .map(|j| {
                let right = j.name.ends_with("_r");
                let mut q = oriented(self.kind, j.along, right);
                if j.arm != 0.0 {
                    q = math::quat_mul(self.hang(j.arm).0, q);
                }
                (
                    format!("{}{}", self.prefix, j.name),
                    j.parent,
                    self.file(self.posed(j.arm, j.at)),
                    math::quat_normalize(math::quat_mul(self.axes, q)),
                )
            })
            .collect()
    }

    /// The body with weights, without clips.
    pub fn scene(&self) -> Scene {
        let skeleton = self.skeleton();
        let bind: Vec<_> = skeleton
            .iter()
            .map(|(_, _, t, r)| math::compose(*t, *r, [1.0; 3]))
            .collect();
        let joints_ = skeleton
            .iter()
            .enumerate()
            .map(|(j, (name, parent, ..))| SceneJoint {
                name: name.clone(),
                parent: *parent,
                local: match parent {
                    Some(p) => math::multiply(&math::invert(&bind[*p]), &bind[j]),
                    None => bind[j],
                },
                inverse_bind: math::invert(&bind[j]),
            })
            .collect();
        let mut body = Body {
            person: self,
            names: joints(self).into_iter().map(|j| j.name).collect(),
            g: PartGeometry {
                name: "body".into(),
                normals: Some(Vec::new()),
                uv0: Some(Vec::new()),
                skin: Some(Vec::new()),
                ..Default::default()
            },
        };
        body.build();
        Scene {
            name: "body".into(),
            parts: vec![ScenePart {
                name: "body".into(),
                object: "body".into(),
                material: Some(0),
                geometry: body.g,
            }],
            materials: vec![SceneMaterial {
                name: "body".into(),
                ..Default::default()
            }],
            joints: joints_,
            ..Default::default()
        }
    }

    /// A walk of one step cycle: `travel` metres forward in `frames` frames.
    /// The arms hang and swing, the feet stay level.
    pub fn walk(&self, frames: usize, travel: f32) -> SourceAnimation {
        let list = joints(self);
        let rest = self.skeleton();
        let k = self.unit;
        let root_carries = self.kind != Kind::Mixamo;
        let local = |world: &[(Quat, Vec3)], j: usize| match rest[j].1 {
            Some(p) => {
                let i = math::quat_conjugate(world[p].0);
                (
                    math::quat_normalize(math::quat_mul(i, world[j].0)),
                    turn(i, sub(world[j].1, world[p].1)),
                )
            }
            None => world[j],
        };
        let bind: Vec<(Quat, Vec3)> = rest.iter().map(|r| (r.3, r.2)).collect();
        let mut out: Vec<SourceJoint> = (0..rest.len())
            .map(|j| {
                let (r, t) = local(&bind, j);
                SourceJoint {
                    name: rest[j].0.clone(),
                    parent: rest[j].1,
                    rest_rotation: r,
                    rest_translation: t,
                    rotations: Some(Vec::new()),
                    translations: Some(Vec::new()),
                }
            })
            .collect();
        for f in 0..frames {
            let t = f as f32 / frames.saturating_sub(1).max(1) as f32;
            let phase = t * std::f32::consts::TAU;
            let step = [0.0, 0.0, travel * t].map(|v| v * k);
            let bob = [0.0, 0.02 * (2.0 * phase).cos() - 0.02, 0.0].map(|v| v * k);
            let mut world: Vec<(Quat, Vec3)> = Vec::new();
            for (j, joint) in list.iter().enumerate() {
                let name = joint.name.as_str();
                let left = name.starts_with("Left") || name.ends_with("_l");
                let s = if left { 1.0 } else { -1.0 };
                // Turn of the joint in the body's axes against the bind pose.
                let swing = |angle: f32| math::axis_quat(0, angle);
                let is = |names: [&str; 2]| names.iter().any(|n| name.contains(n));
                let thigh = -0.45 * (phase.sin() * s) - 0.1;
                let bend = 0.55
                    * (0.5 - 0.5 * (phase + if left { 0.0 } else { std::f32::consts::PI }).cos());
                let body: Quat = if is(["UpLeg", "thigh"]) {
                    swing(thigh)
                } else if is(["Foot", "foot"]) || is(["Toe", "ball"]) {
                    [0.0, 0.0, 0.0, 1.0]
                } else if is(["LeftLeg", "calf"]) || name == "RightLeg" {
                    swing(thigh + bend)
                } else if joint.arm != 0.0 {
                    let hang = math::axis_quat(2, -(80.0 - self.arms).to_radians() * joint.arm);
                    let upper = swing(0.4 * phase.sin() * s);
                    let elbow = is(["Fore", "lower"]) || is(["Hand", "hand"]) || {
                        ["index", "middle", "ring", "pinky", "thumb"]
                            .iter()
                            .any(|n| name.contains(n))
                    };
                    let bent = if elbow {
                        swing(-0.3)
                    } else {
                        [0.0, 0.0, 0.0, 1.0]
                    };
                    math::quat_mul(math::quat_mul(upper, bent), hang)
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                };
                let world_turn = math::quat_mul(
                    math::quat_mul(self.axes, body),
                    math::quat_conjugate(self.axes),
                );
                let r = math::quat_normalize(math::quat_mul(world_turn, rest[j].3));
                let mut at = match joint.parent {
                    Some(p) => {
                        let own = local(&bind, j).1;
                        add(world[p].1, turn(world[p].0, own))
                    }
                    None => rest[j].2,
                };
                if name == "root" {
                    at = add(at, turn(self.axes, step));
                } else if matches!(name, "Hips" | "pelvis") {
                    at = add(at, turn(self.axes, bob));
                    if !root_carries {
                        at = add(at, turn(self.axes, step));
                    }
                }
                world.push((r, at));
            }
            for (j, joint) in out.iter_mut().enumerate() {
                let (r, at) = local(&world, j);
                joint.rotations.as_mut().unwrap().push(r);
                joint.translations.as_mut().unwrap().push(at);
            }
        }
        SourceAnimation {
            name: "walk".into(),
            frames,
            joints: out,
            rest_of_nodes: false,
        }
    }

    /// [`Self::scene`] with [`Self::walk`] as its clip.
    pub fn walking(&self, frames: usize, travel: f32) -> Scene {
        let walk = self.walk(frames, travel);
        let mut scene = self.scene();
        scene.clips.push(SceneClip {
            name: "walk".into(),
            frame_rate: crate::resource::anim::FRAME_RATE,
            tracks: walk
                .joints
                .into_iter()
                .enumerate()
                .map(|(joint, j)| JointTrack {
                    joint,
                    rotations: j.rotations.unwrap(),
                    translations: j.translations.unwrap(),
                    scales: Vec::new(),
                })
                .collect(),
        });
        scene
    }
}

struct Body<'a> {
    person: &'a Person,
    names: Vec<String>,
    g: PartGeometry,
}

/// A ring of a tube: middle, half width and half depth, weights.
type Ring = (Vec3, f32, f32, Vec<(String, f32)>);

impl Body<'_> {
    fn joint(&self, name: &str) -> u16 {
        self.names.iter().position(|n| n == name).expect(name) as u16
    }

    /// A closed tube through `rings`, across `side` and `front`.
    fn tube(&mut self, arm: f32, side: Vec3, front: Vec3, rings: &[Ring]) {
        const N: usize = 12;
        let first = self.g.positions.len() as u32;
        let mut points: Vec<(Vec3, Vec<(String, f32)>)> = Vec::new();
        for (at, a, b, w) in rings {
            for k in 0..N {
                let (s, c) = (k as f32 / N as f32 * std::f32::consts::TAU).sin_cos();
                let p = [0, 1, 2].map(|i| at[i] + side[i] * c * a + front[i] * s * b);
                points.push((p, w.clone()));
            }
        }
        for ring in [&rings[0], &rings[rings.len() - 1]] {
            points.push((ring.0, ring.3.clone()));
        }
        let mut tris: Vec<[u32; 3]> = Vec::new();
        let n = N as u32;
        for r in 0..rings.len() as u32 - 1 {
            for k in 0..n {
                let (a, b) = (r * n + k, r * n + (k + 1) % n);
                tris.push([a, b, b + n]);
                tris.push([a, b + n, a + n]);
            }
        }
        let caps = rings.len() as u32 * n;
        let last = caps - n;
        for k in 0..n {
            tris.push([caps, (k + 1) % n, k]);
            tris.push([caps + 1, last + k, last + (k + 1) % n]);
        }
        let places: Vec<Vec3> = points
            .iter()
            .map(|(p, _)| {
                let mut p = *p;
                p[1] = leg(p[1], self.person.legs);
                self.person.posed(arm, p)
            })
            .collect();
        // Outwards, whichever way the rings run.
        let mut volume = 0.0;
        for t in &tris {
            let [a, b, c] = t.map(|i| places[i as usize]);
            volume += a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]);
        }
        if volume < 0.0 {
            tris.iter_mut().for_each(|t| t.swap(1, 2));
        }
        let mut normals = vec![[0f32; 3]; places.len()];
        for t in &tris {
            let [a, b, c] = t.map(|i| places[i as usize]);
            let (u, v) = (sub(b, a), sub(c, a));
            let x = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            for i in t {
                normals[*i as usize] = add(normals[*i as usize], x);
            }
        }
        for (i, (_, weights)) in points.iter().enumerate() {
            self.g.positions.push(self.person.file(places[i]));
            let normal = turn(self.person.axes, math::normalize3(normals[i]));
            self.g.normals.as_mut().unwrap().push(normal);
            self.g.uv0.as_mut().unwrap().push([
                (i % N) as f32 / N as f32,
                (i / N) as f32 / rings.len() as f32,
            ]);
            let mut skin = ([0u16; 4], [0f32; 4]);
            let sum: f32 = weights.iter().map(|w| w.1).sum();
            for (k, (name, w)) in weights.iter().take(4).enumerate() {
                skin.0[k] = self.joint(name);
                skin.1[k] = w / sum;
            }
            self.g.skin.as_mut().unwrap().push(skin);
        }
        self.g
            .triangles
            .extend(tris.iter().map(|t| t.map(|i| i + first)));
    }

    /// Weights at `x` of a chain: each joint holds from its place to the
    /// next, blended over `soft` around the joints.
    fn chain(joints: &[(&str, f32)], x: f32, soft: f32) -> Vec<(String, f32)> {
        let mut out = vec![(joints[0].0.to_owned(), 1.0)];
        for (name, at) in &joints[1..] {
            let t = ((x - at) / soft * 0.5 + 0.5).clamp(0.0, 1.0);
            if t <= 0.0 {
                break;
            }
            out.iter_mut().for_each(|w| w.1 *= 1.0 - t);
            out.push(((*name).to_owned(), t));
        }
        out.retain(|w| w.1 > 0.0);
        out
    }

    fn build(&mut self) {
        let kind = self.person.kind;
        let mixamo = kind == Kind::Mixamo;
        let spine: &[(&str, f32)] = match kind {
            Kind::Mixamo => &[
                ("Hips", 0.9),
                ("Spine", 1.09),
                ("Spine1", 1.2),
                ("Spine2", 1.32),
                ("Neck", 1.5),
                ("Head", 1.59),
            ],
            Kind::Ue4 => &[
                ("pelvis", 0.9),
                ("spine_01", 1.07),
                ("spine_02", 1.19),
                ("spine_03", 1.32),
                ("neck_01", 1.5),
                ("head", 1.6),
            ],
            Kind::Ue5 => &[
                ("pelvis", 0.9),
                ("spine_01", 1.0),
                ("spine_02", 1.08),
                ("spine_03", 1.17),
                ("spine_04", 1.25),
                ("spine_05", 1.36),
                ("neck_01", 1.5),
                ("neck_02", 1.55),
                ("head", 1.6),
            ],
        };
        const X: Vec3 = [1.0, 0.0, 0.0];
        const Y: Vec3 = [0.0, 1.0, 0.0];
        const Z: Vec3 = [0.0, 0.0, 1.0];
        let trunk: Vec<Ring> = [
            (0.88, 0.10, 0.07),
            (0.93, 0.16, 0.11),
            (1.02, 0.155, 0.11),
            (1.10, 0.14, 0.10),
            (1.20, 0.145, 0.10),
            (1.30, 0.165, 0.115),
            (1.40, 0.175, 0.115),
            (1.47, 0.14, 0.09),
            (1.505, 0.065, 0.065),
            (1.56, 0.06, 0.065),
            (1.60, 0.065, 0.085),
            (1.65, 0.078, 0.10),
            (1.72, 0.08, 0.105),
            (1.78, 0.06, 0.075),
            (1.80, 0.02, 0.02),
        ]
        .into_iter()
        .map(|(y, a, b)| ([0.0, y, 0.0], a, b, Self::chain(spine, y, 0.05)))
        .collect();
        self.tube(0.0, X, Z, &trunk);
        // A nose, to see where the face is.
        let nose: Vec<Ring> = [(0.09, 0.02), (0.13, 0.008)]
            .into_iter()
            .map(|(z, r)| ([0.0, 1.66, z], r, r, Self::chain(spine, 1.8, 0.05)))
            .collect();
        self.tube(0.0, X, Y, &nose);
        for (side, s, m) in [("Left", "l", 1.0f32), ("Right", "r", -1.0)] {
            let n = |mix: &str, ue: &str| {
                if mixamo {
                    format!("{side}{mix}")
                } else {
                    format!("{ue}_{s}")
                }
            };
            let (clav, upper, fore, hand) = (
                n("Shoulder", "clavicle"),
                n("Arm", "upperarm"),
                n("ForeArm", "lowerarm"),
                n("Hand", "hand"),
            );
            let (tw1, tw2) = (n("", "upperarm_twist_01"), n("", "lowerarm_twist_01"));
            let mut arm = vec![(clav.as_str(), 0.0), (upper.as_str(), 0.18)];
            if !mixamo {
                arm.push((&tw1, 0.32));
            }
            arm.push((&fore, 0.46));
            if !mixamo {
                arm.push((&tw2, 0.60));
            }
            arm.push((&hand, 0.72));
            let rings: Vec<Ring> = [
                (0.12, 0.05, 0.05),
                (0.17, 0.062, 0.062),
                (0.22, 0.056, 0.056),
                (0.28, 0.05, 0.05),
                (0.34, 0.046, 0.046),
                (0.40, 0.043, 0.043),
                (0.44, 0.041, 0.041),
                (0.48, 0.041, 0.041),
                (0.53, 0.042, 0.04),
                (0.59, 0.038, 0.035),
                (0.65, 0.032, 0.028),
                (0.70, 0.03, 0.023),
                (0.74, 0.037, 0.02),
                (0.79, 0.045, 0.017),
                (0.83, 0.042, 0.014),
            ]
            .into_iter()
            .map(|(x, a, b)| ([x * m, 1.45, -0.01], a, b, Self::chain(&arm, x, 0.05)))
            .collect();
            self.tube(m, Z, Y, &rings);
            for (mix, ue, z, long) in FINGERS {
                let name = |i: usize| {
                    if mixamo {
                        format!("{side}Hand{mix}{i}")
                    } else {
                        format!("{ue}_{i:02}_{s}")
                    }
                };
                let names = [name(1), name(2), name(3)];
                let at = [0.81, 0.81 + long * 0.42, 0.81 + long * 0.72];
                let list = [
                    (hand.as_str(), 0.0),
                    (names[0].as_str(), at[0]),
                    (names[1].as_str(), at[1]),
                    (names[2].as_str(), at[2]),
                ];
                let rings: Vec<Ring> = [0.0, 0.2, 0.42, 0.55, 0.72, 0.85, 1.0]
                    .into_iter()
                    .map(|t| {
                        let x = 0.81 + long * t;
                        let r = 0.0095 - 0.003 * t;
                        ([x * m, 1.45, z - 0.01], r, r, Self::chain(&list, x, 0.012))
                    })
                    .collect();
                self.tube(m, Z, Y, &rings);
            }
            let thumb = |i: usize| {
                if mixamo {
                    format!("{side}HandThumb{i}")
                } else {
                    format!("thumb_{i:02}_{s}")
                }
            };
            let names = [thumb(1), thumb(2), thumb(3)];
            let list = [
                (names[0].as_str(), 0.0),
                (names[1].as_str(), 0.035),
                (names[2].as_str(), 0.065),
            ];
            let rings: Vec<Ring> = [-0.015f32, 0.015, 0.035, 0.05, 0.065, 0.09]
                .into_iter()
                .map(|t| {
                    let at = [(0.745 + t * 0.7) * m, 1.44, 0.025 + t * 0.7];
                    (at, 0.011, 0.011, Self::chain(&list, t, 0.012))
                })
                .collect();
            self.tube(m, [-0.707 * m, 0.0, 0.707], Y, &rings);

            let (thigh, calf, foot, ball) = (
                n("UpLeg", "thigh"),
                n("Leg", "calf"),
                n("Foot", "foot"),
                n("ToeBase", "ball"),
            );
            let hips = if mixamo { "Hips" } else { "pelvis" };
            let list = [
                (hips, -2.0),
                (thigh.as_str(), -0.93),
                (calf.as_str(), -0.5),
                (foot.as_str(), -0.09),
            ];
            let rings: Vec<Ring> = [
                (0.96, 0.075, 0.09),
                (0.90, 0.085, 0.09),
                (0.80, 0.08, 0.08),
                (0.68, 0.07, 0.07),
                (0.57, 0.06, 0.06),
                (0.52, 0.055, 0.058),
                (0.48, 0.053, 0.056),
                (0.42, 0.053, 0.06),
                (0.34, 0.052, 0.058),
                (0.24, 0.043, 0.046),
                (0.15, 0.036, 0.04),
                (0.10, 0.037, 0.042),
                (0.05, 0.037, 0.045),
            ]
            .into_iter()
            .map(|(y, a, b)| {
                let z = if y > 0.5 {
                    0.01 * (0.93 - y) / 0.43
                } else {
                    0.01 - 0.03 * (0.5 - y) / 0.41
                };
                ([0.095 * m, y, z], a, b, Self::chain(&list, -y, 0.07))
            })
            .collect();
            self.tube(0.0, X, Z, &rings);
            let list = [(foot.as_str(), -1.0), (ball.as_str(), 0.11)];
            let rings: Vec<Ring> = [
                (-0.075, 0.025, 0.03, 0.03),
                (-0.05, 0.036, 0.045, 0.045),
                (0.02, 0.040, 0.042, 0.042),
                (0.07, 0.045, 0.032, 0.032),
                (0.12, 0.047, 0.024, 0.024),
                (0.16, 0.042, 0.02, 0.02),
                (0.19, 0.022, 0.012, 0.012),
            ]
            .into_iter()
            .map(|(z, a, b, y)| ([0.1 * m, y, z], a, b, Self::chain(&list, z, 0.04)))
            .collect();
            self.tube(0.0, X, Y, &rings);
        }
    }
}

/// A skeleton with the names and conventions of the game's human one, from
/// round numbers: 1.0 high, arms hanging 50° down, the X axis of a limb along
/// it, with the twist and hip bones.
pub fn game_skeleton() -> Skeleton {
    use crate::hash::sdbm;
    let mut list: Vec<(u32, Option<usize>, Vec3, Vec3)> = Vec::new();
    const NONE: Vec3 = [0.0; 3];
    let mut put = |hash: u32, parent: Option<u32>, at: Vec3, along: Vec3| {
        let parent = parent.map(|p| list.iter().position(|b| b.0 == p).expect("the parent bone"));
        list.push((hash, parent, at, along));
    };
    let h = |name: &str| sdbm(name.as_bytes());
    let mut named = |name: &str, parent: &str, at: Vec3, along: Vec3| {
        let parent = (!parent.is_empty()).then(|| h(parent));
        put(h(name), parent, at, along);
    };
    named("m_root", "", [0.0; 3], NONE);
    named("m_pelvis", "m_root", [0.0, 0.54, 0.0], NONE);
    named("m_lumbar", "m_pelvis", [0.0, 0.625, 0.0], NONE);
    named("m_thoracic", "m_lumbar", [0.0, 0.72, -0.01], NONE);
    named("m_neck1", "m_thoracic", [0.0, 0.85, -0.02], NONE);
    named("m_neck2", "m_neck1", [0.0, 0.905, -0.005], NONE);
    let (s50, c50) = 50f32.to_radians().sin_cos();
    for (s, m) in [("l", 1.0f32), ("r", -1.0)] {
        let n = |name: &str| format!("{s}_{name}");
        let along = [c50 * m, -s50, 0.0];
        let shoulder = [0.1 * m, 0.807, -0.015];
        let down = |t: f32| add(shoulder, along.map(|v| v * t));
        named(
            &n("clav"),
            "m_thoracic",
            [0.02 * m, 0.83, 0.0],
            [m, 0.0, 0.0],
        );
        named(&n("shoulder"), &n("clav"), shoulder, along);
        named(&n("elbow"), &n("shoulder"), down(0.163), along);
        named(&n("elbowtwist"), &n("elbow"), down(0.293), along);
        named(&n("wrist"), &n("elbowtwist"), down(0.307), along);
        named(&n("weapon"), &n("wrist"), down(0.36), along);
        for (finger, z, long) in [
            ("index", 0.014, 0.048),
            ("finger", 0.004, 0.052),
            ("ring", -0.007, 0.048),
            ("pinky", -0.017, 0.038),
        ] {
            let mut above = n("wrist");
            for i in 1..=3 {
                let name = n(&format!("{finger}{i}"));
                let mut at = down(0.36 + long * [0.0, 0.42, 0.72][i - 1]);
                at[2] += z;
                named(&name, &above, at, along);
                above = name;
            }
        }
        let mut above = n("wrist");
        for i in 1..=3 {
            let name = n(&format!("thumb{i}"));
            let t = [0.0, 0.018, 0.035][i - 1];
            let mut at = down(0.322 + t * 0.7);
            at[2] += 0.015 + t * 0.7;
            named(
                &name,
                &above,
                at,
                math::normalize3([along[0], along[1], 1.0]),
            );
            above = name;
        }
        let leg = [0.0, -1.0, 0.0];
        named(&n("hip"), "m_pelvis", [0.058 * m, 0.513, -0.005], leg);
        named(&n("knee"), &n("hip"), [0.058 * m, 0.282, 0.008], leg);
        named(&n("ankle"), &n("knee"), [0.058 * m, 0.05, -0.018], NONE);
        named(&n("ball"), &n("ankle"), [0.058 * m, 0.012, 0.044], NONE);
    }
    for (i, (s, m)) in [("l", 1.0f32), ("r", -1.0)].into_iter().enumerate() {
        let along = [c50 * m, -s50, 0.0];
        let shoulder = [0.1 * m, 0.807, -0.015];
        let down = |t: f32| add(shoulder, along.map(|v| v * t));
        let [upper, fore] = [[0x37E5_9739, 0x3E00_9A00], [0x868B_07B3, 0x0931_4806]][i];
        put(upper, Some(h(&format!("{s}_shoulder"))), down(0.08), along);
        put(fore, Some(h(&format!("{s}_elbow"))), down(0.23), along);
        let side = [0x5601_CC22u32, 0x5601_CC28][i];
        put(side, Some(h("m_pelvis")), [0.08 * m, 0.5, 0.0], NONE);
    }
    let globals: Vec<_> = list
        .iter()
        .map(|b| {
            let q = if b.3 == NONE {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                between([1.0, 0.0, 0.0], b.3)
            };
            math::compose(b.2, q, [1.0; 3])
        })
        .collect();
    Skeleton {
        name_hash: sdbm(b"this_lod1"),
        name: "this_lod1".into(),
        bones: list
            .iter()
            .zip(&globals)
            .map(|(b, m)| Bone {
                hash: b.0,
                name: crate::resource::names::bone_names().get(b.0),
                parent: b.1,
                bind_index: -1,
                bind_type: 1,
                inverse_bind: math::invert(m),
            })
            .collect(),
    }
}
