//! Bodies of other programs ([`crate::testing::person`]) on the skeleton of
//! the game: models and animations.

use super::rig::{Rigged, on_skeleton, weighted};
use crate::hash::sdbm;
use crate::resource::anim::BoneTrack;
use crate::resource::mesh_build::PartMorph;
use crate::resource::rcb::Skeleton;
use crate::scene::humanoid::Travel;
use crate::scene::math;
use crate::scene::retarget::{RetargetOptions, Retargeted, retarget};
use crate::scene::rigmap::{self, BoneChoice, BoneMap, Mapping, Pose};
use crate::testing::person::{Kind, Person, game_skeleton};

type Vec3 = [f32; 3];

const KINDS: [Kind; 3] = [Kind::Mixamo, Kind::Ue4, Kind::Ue5];

/// People as they come: T-poses and arms down, metres and centimetres, Z up,
/// looking the other way, tall with long legs, small with short ones.
fn people() -> Vec<Person> {
    let mut out = Vec::new();
    for kind in KINDS {
        out.push(Person::new(kind));
        out.push(Person {
            arms: 0.0,
            unit: 100.0,
            // Unreal: Z up, looking along −Y.
            axes: math::axis_quat(0, std::f32::consts::FRAC_PI_2),
            ..Person::new(kind)
        });
        out.push(Person {
            arms: 60.0,
            height: 2.1,
            legs: 1.15,
            axes: math::axis_quat(1, std::f32::consts::PI),
            ..Person::new(kind)
        });
        out.push(Person {
            arms: 30.0,
            height: 1.3,
            legs: 0.8,
            ..Person::new(kind)
        });
    }
    out
}

fn mapping(person: &Person, choice: &BoneChoice) -> Mapping {
    let joints = person.skeleton();
    let names: Vec<(&str, Option<usize>)> = joints.iter().map(|j| (j.0.as_str(), j.1)).collect();
    rigmap::resolve(&names, choice).unwrap().expect("a map")
}

fn rigged(person: &Person, skeleton: &Skeleton) -> Rigged {
    let scene = person.scene();
    let map = mapping(person, &BoneChoice::default());
    on_skeleton(
        &scene,
        &map,
        skeleton.clone(),
        Pose::Auto,
        &weighted(&scene),
    )
    .unwrap()
}

fn bone(skeleton: &Skeleton, name: &str) -> usize {
    let hash = sdbm(name.as_bytes());
    skeleton.bones.iter().position(|b| b.hash == hash).unwrap()
}

fn distance(a: Vec3, b: Vec3) -> f32 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()
}

#[test]
fn skeletons_are_recognised() {
    for (kind, id) in KINDS.into_iter().zip(["mixamo", "ue4", "ue5"]) {
        for prefix in ["", "mixamorig:", "mixamorig7:", "Armature|mixamorig12_"] {
            let person = Person {
                prefix: prefix.into(),
                ..Person::new(kind)
            };
            let map = mapping(&person, &BoneChoice::default());
            assert_eq!(map.origin.id(), id, "prefix `{prefix}`");
            let mapped = map.bones.iter().flatten().count();
            // 21 of the body, 30 of the fingers; the mannequins have a root.
            assert_eq!(mapped, if kind == Kind::Mixamo { 51 } else { 52 });
        }
    }
    // The game's own names, and a thing that is no person.
    let own = game_skeleton();
    let names: Vec<(&str, Option<usize>)> = own
        .bones
        .iter()
        .map(|b| (b.name.unwrap_or("37e59739"), b.parent))
        .collect();
    let map = rigmap::resolve(&names, &BoneChoice::default()).unwrap();
    assert!(!map.unwrap().foreign());
    let door = [("frame", None), ("door", Some(0))];
    assert!(
        rigmap::resolve(&door, &BoneChoice::default())
            .unwrap()
            .is_none()
    );
}

#[test]
fn every_known_map_names_bones_of_the_game() {
    for map in rigmap::known_maps() {
        let file = BoneMap {
            version: 1,
            name: map.name.clone(),
            bones: map.bones.clone(),
        };
        let again = BoneMap::parse(&file.text().unwrap()).unwrap();
        assert_eq!(again, file);
        let mut bones: Vec<&String> = map.bones.values().collect();
        bones.sort();
        bones.dedup();
        assert_eq!(bones.len(), map.bones.len(), "{}: one bone twice", map.id);
    }
}

#[test]
fn single_bones_and_files_change_the_map() {
    let person = Person::new(Kind::Mixamo);
    let mut choice = BoneChoice::default();
    choice.assign("LeftHand = l_weapon").unwrap();
    choice.assign("mixamorig:RightToeBase=").unwrap();
    assert!(choice.assign("LeftHand").is_err());
    let map = mapping(&person, &choice);
    let names = person.skeleton();
    let of = |map: &Mapping, name: &str| {
        let j = names.iter().position(|j| j.0.ends_with(name)).unwrap();
        map.bones[j]
    };
    assert_eq!(of(&map, ":LeftHand"), Some(sdbm(b"l_weapon")));
    assert_eq!(of(&map, "RightToeBase"), None);
    assert!(!map.bones.contains(&Some(sdbm(b"l_wrist"))));

    // Saved and loaded it says the same, and serves the same file under
    // another prefix.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my.toml");
    map.to_file().save(&path).unwrap();
    let loaded = BoneChoice {
        map: path.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let other = Person {
        prefix: "mixamorig3:".into(),
        ..person.clone()
    };
    assert_eq!(mapping(&other, &loaded).bones, map.bones);

    // The old JSON of `anim import --map` (game bone → joint) reads too.
    let old = BoneMap::parse(r#"{"m_pelvis": "Hips", "l_wrist": "LeftHand"}"#).unwrap();
    assert_eq!(old.bones["Hips"], "m_pelvis");

    // What is wrong says so.
    let joints: Vec<(&str, Option<usize>)> = names.iter().map(|j| (j.0.as_str(), j.1)).collect();
    let mut wrong = BoneChoice::default();
    wrong.assign("LeftHand=l_palm").unwrap();
    let e = rigmap::resolve(&joints, &wrong).unwrap_err().to_string();
    assert!(e.contains("l_palm"), "{e}");
    let mut wrong = BoneChoice::default();
    wrong.assign("Tail=m_pelvis").unwrap();
    let e = rigmap::resolve(&joints, &wrong).unwrap_err().to_string();
    assert!(e.contains("Tail"), "{e}");
    let wrong = BoneChoice {
        map: "biped".into(),
        ..Default::default()
    };
    let e = rigmap::resolve(&joints, &wrong).unwrap_err().to_string();
    assert!(e.contains("ue5"), "{e}");
}

/// Joints the game lacks give their weights to those around them.
#[test]
fn extra_joints_are_folded() {
    let skeleton = game_skeleton();
    let row = |rig: &Rigged, joint: &str| {
        rig.report
            .joints
            .iter()
            .find(|j| j.joint.ends_with(joint))
            .cloned()
            .unwrap()
    };
    let mixamo = rigged(&Person::new(Kind::Mixamo), &skeleton);
    // Spine1 lies between m_lumbar and m_thoracic, nearer the first.
    let spine = row(&mixamo, "Spine1");
    assert!(spine.bone.is_none() && spine.folded.len() == 2, "{spine:?}");
    assert!(spine.folded[0].starts_with("m_lumbar 5"), "{spine:?}");
    assert_eq!(row(&mixamo, "HeadTop_End").folded, ["m_neck2"]);
    assert_eq!(row(&mixamo, "LeftEye").folded, ["m_neck2"]);
    let ue5 = rigged(&Person::new(Kind::Ue5), &skeleton);
    assert_eq!(row(&ue5, "upperarm_twist_01_l").folded, ["l_shoulder"]);
    assert_eq!(row(&ue5, "calf_twist_01_r").folded, ["r_knee"]);
    assert_eq!(row(&ue5, "index_metacarpal_l").folded, ["l_wrist"]);
    assert_eq!(row(&ue5, "neck_02").folded.len(), 2);
    assert_eq!(row(&ue5, "root").bone.as_deref(), Some("m_root"));
    // Weights stay whole, on bones of the skeleton.
    for rig in [&mixamo, &ue5] {
        for (j, w) in rig.scene.parts[0].geometry.skin.iter().flatten() {
            assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-3);
            assert!(j.iter().all(|&j| usize::from(j) < skeleton.bones.len()));
        }
    }
}

/// Whatever pose, size and axes a body comes in, it stands in the pose of the
/// game: joints on joints, soles on the ground, nothing torn.
#[test]
fn models_take_the_pose_of_the_game() {
    let skeleton = game_skeleton();
    let game: Vec<Vec3> = skeleton
        .bind_globals()
        .iter()
        .map(math::translation_of)
        .collect();
    for person in people() {
        let what = format!("{person:?}");
        let source = person.scene();
        let rig = rigged(&person, &skeleton);
        assert!(rig.report.fitted, "{what}");
        assert!(rig.warnings.is_empty(), "{what}: {:?}", rig.warnings);
        let g = &rig.scene.parts[0].geometry;
        let old = &source.parts[0].geometry;
        let (low, high) = g
            .positions
            .iter()
            .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p[1]), a.1.max(p[1])));
        assert!(low.abs() < 0.012, "{what}: the soles are at {low}");
        assert!(
            (0.97..1.06).contains(&high),
            "{what}: the head is at {high}"
        );
        // The mesh is around the bones: the vertices of a hand near the hand.
        for (name, far) in [
            ("l_wrist", 0.09),
            ("r_wrist", 0.09),
            ("l_ankle", 0.10),
            ("r_ball", 0.08),
            ("l_index3", 0.04),
            ("r_pinky3", 0.04),
        ] {
            let b = bone(&skeleton, name);
            let mut n = 0;
            for (p, (j, w)) in g.positions.iter().zip(g.skin.as_ref().unwrap()) {
                if usize::from(j[0]) == b && w[0] > 0.9 {
                    n += 1;
                    let d = distance(*p, game[b]);
                    assert!(d < far, "{what}: {name} has a vertex {d} away");
                }
            }
            assert!(n > 5, "{what}: {name}");
        }
        // No edge is stretched far beyond the size of the body.
        let k = rig.report.scale;
        for t in &g.triangles {
            for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                let (a, b) = (t[a] as usize, t[b] as usize);
                let now = distance(g.positions[a], g.positions[b]);
                let was = distance(old.positions[a], old.positions[b]) * k;
                assert!(
                    now < was * 2.2 + 0.012,
                    "{what}: an edge of {was} became {now} at {:?}",
                    g.positions[a]
                );
            }
        }
        // Normals look outwards still.
        for (t, n) in g.triangles.iter().zip(0..) {
            let [a, b, c] = t.map(|i| g.positions[i as usize]);
            let u = [0, 1, 2].map(|i| b[i] - a[i]);
            let v = [0, 1, 2].map(|i| c[i] - a[i]);
            let x = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            if x.iter().map(|v| v * v).sum::<f32>().sqrt() < 2e-5 {
                continue;
            }
            let x = math::normalize3(x);
            let normals = g.normals.as_ref().unwrap();
            let sum = t.iter().fold([0f32; 3], |s, &i| {
                [0, 1, 2].map(|k| s[k] + normals[i as usize][k])
            });
            let sum = math::normalize3(sum);
            let dot: f32 = (0..3).map(|k| sum[k] * x[k]).sum();
            assert!(dot > 0.2, "{what}: triangle {n} against its normals: {dot}");
        }
    }
}

/// The same person in a T-pose and with the arms down gives the same model.
/// The moves of a shape key turn and grow with the vertices they belong to.
#[test]
fn shape_keys_move_with_the_model() {
    let skeleton = game_skeleton();
    for person in people() {
        let map = mapping(&person, &BoneChoice::default());
        let take = |scene: &crate::scene::Scene| {
            let used = weighted(scene);
            on_skeleton(scene, &map, skeleton.clone(), Pose::Auto, &used).unwrap()
        };
        let mut plain = person.scene();
        // A centimetre, in the unit of the file.
        let step = [0.01 * person.unit, 0.0, 0.0];
        let mut pushed = plain.clone();
        for part in &mut plain.parts {
            let deltas = vec![step; part.geometry.positions.len()];
            part.geometry.morphs = vec![PartMorph {
                name: "push".into(),
                deltas,
            }];
        }
        for p in pushed
            .parts
            .iter_mut()
            .flat_map(|p| &mut p.geometry.positions)
        {
            *p = [0, 1, 2].map(|k| p[k] + step[k]);
        }
        let (plain, pushed) = (take(&plain), take(&pushed));
        for (a, b) in plain.scene.parts.iter().zip(&pushed.scene.parts) {
            let (a, b) = (&a.geometry, &b.geometry);
            for (v, d) in a.morphs[0].deltas.iter().enumerate() {
                let moved = [0, 1, 2].map(|k| a.positions[v][k] + d[k]);
                assert!(distance(moved, b.positions[v]) < 0.004, "vertex {v}: {d:?}");
            }
        }
    }
}

#[test]
fn the_pose_of_the_file_does_not_matter() {
    let skeleton = game_skeleton();
    for kind in KINDS {
        let of = |arms: f32| {
            let person = Person {
                arms,
                ..Person::new(kind)
            };
            rigged(&person, &skeleton).scene.parts.remove(0).geometry
        };
        let (a, b) = (of(0.0), of(50.0));
        let far = a
            .positions
            .iter()
            .zip(&b.positions)
            .map(|(a, b)| distance(*a, *b))
            .fold(0.0, f32::max);
        // Around the shoulder the skin itself is folded differently.
        assert!(far < 0.05, "{kind:?}: {far}");
        let skin = a.skin.as_ref().unwrap();
        let elbow = bone(&skeleton, "l_elbow") as u16;
        for (i, (j, w)) in skin.iter().enumerate() {
            if j[0] == elbow && w[0] > 0.7 {
                assert!(distance(a.positions[i], b.positions[i]) < 0.004);
            }
        }
    }
}

/// The arm has the twist bones of the game, as its own clothes do.
#[test]
fn arms_use_the_twist_bones() {
    let skeleton = game_skeleton();
    let rig = rigged(&Person::new(Kind::Mixamo), &skeleton);
    for hash in [0x37E5_9739u32, 0x3E00_9A00, sdbm(b"r_elbowtwist")] {
        let b = skeleton.bones.iter().position(|b| b.hash == hash).unwrap();
        let used = rig.scene.parts[0]
            .geometry
            .skin
            .iter()
            .flatten()
            .any(|(j, w)| (0..4).any(|k| usize::from(j[k]) == b && w[k] > 0.4));
        assert!(used, "{hash:08x}");
    }
}

#[test]
fn a_hat_without_weights_goes_with_the_head() {
    let skeleton = game_skeleton();
    let person = Person::new(Kind::Mixamo);
    let mut scene = person.scene();
    let mut hat = scene.parts[0].clone();
    hat.name = "hat".into();
    hat.geometry.name = "hat".into();
    hat.geometry.skin = None;
    for p in &mut hat.geometry.positions {
        *p = [p[0] * 0.2, 1.8 + p[1] * 0.05, p[2] * 0.2];
    }
    scene.parts.push(hat);
    let map = mapping(&person, &BoneChoice::default());
    let used = weighted(&scene);
    let rig = on_skeleton(&scene, &map, skeleton.clone(), Pose::Auto, &used).unwrap();
    assert!(
        rig.warnings.iter().any(|w| w.contains("`hat`")),
        "{:?}",
        rig.warnings
    );
    let g = &rig.scene.parts[1].geometry;
    let head = bone(&skeleton, "m_neck2") as u16;
    assert!(
        g.skin
            .iter()
            .flatten()
            .all(|(j, w)| j[0] == head && w[0] == 1.0)
    );
    assert!(g.positions.iter().all(|p| (0.98..1.1).contains(&p[1])));
}

fn walk(person: &Person, skeleton: &Skeleton, options: &RetargetOptions) -> Retargeted {
    let bones: Vec<usize> = (0..skeleton.bones.len()).collect();
    retarget(&person.walk(31, 1.4), skeleton, &bones, options).unwrap()
}

/// Bone → model space per frame.
fn world(skeleton: &Skeleton, tracks: &[BoneTrack], f: usize) -> Vec<crate::resource::rcb::Mat4> {
    let mut out: Vec<crate::resource::rcb::Mat4> = Vec::new();
    for (b, track) in tracks.iter().enumerate() {
        let local = math::compose(track.translations[f], track.rotations[f], [1.0; 3]);
        out.push(match skeleton.bones[b].parent {
            Some(p) => math::multiply(&out[p], &local),
            None => local,
        });
    }
    out
}

/// Feet stand where the file has them, arms point where they point, whatever
/// the pose, size and axes of the file.
#[test]
fn walks_keep_feet_and_arms() {
    let skeleton = game_skeleton();
    let at = |name: &str| bone(&skeleton, name);
    for person in people() {
        let what = format!("{person:?}");
        let done = walk(&person, &skeleton, &RetargetOptions::default());
        let rig = done.rig.as_ref().expect("a foreign skeleton");
        assert!(rig.fitted && done.warnings.is_empty(), "{what}");
        let source = person.walk(31, 1.4);
        let joints: Vec<&str> = source.joints.iter().map(|j| j.name.as_str()).collect();
        let joint = |mix: &str, ue: &str| {
            let name = if person.kind == Kind::Mixamo { mix } else { ue };
            joints
                .iter()
                .position(|n| n.trim_start_matches("mixamorig:") == name)
                .unwrap()
        };
        let tall = person.height / 1.8;
        for f in 0..31 {
            let mut from: Vec<crate::resource::rcb::Mat4> = Vec::new();
            for j in &source.joints {
                let local = math::compose(
                    j.translations.as_ref().unwrap()[f],
                    j.rotations.as_ref().unwrap()[f],
                    [1.0; 3],
                );
                from.push(match j.parent {
                    Some(p) => math::multiply(&from[p], &local),
                    None => local,
                });
            }
            let back = math::invert(&math::quat_matrix(person.axes));
            let place = |j: usize| {
                math::point(&back, math::translation_of(&from[j])).map(|v| v / person.unit)
            };
            let now = world(&skeleton, &done.tracks, f);
            let game = |b: usize| math::translation_of(&now[b]);
            // Ankles: the same step against the leg.
            for (mix, ue, name) in [
                ("LeftFoot", "foot_l", "l_ankle"),
                ("RightFoot", "foot_r", "r_ankle"),
            ] {
                let foot = place(joint(mix, ue));
                let hips = place(joint("Hips", "pelvis"));
                let leg = done.scale * person.unit;
                let want = [(foot[2] - hips[2]) * leg, foot[1]];
                let have = [
                    game(at(name))[2] - game(at("m_pelvis"))[2],
                    game(at(name))[1],
                ];
                assert!(
                    (want[0] - have[0]).abs() < 0.02,
                    "{what} frame {f}: {name} is {} ahead of the hips, not {}",
                    have[0],
                    want[0]
                );
                // Height above where it stands, in the size of the game.
                let lift = (want[1] - 0.09 * tall) * leg;
                let have = have[1] - 0.05;
                assert!(
                    (lift - have).abs() < 0.02,
                    "{what} frame {f}: {lift} {have}"
                );
            }
            // The arms point the same way.
            for (a, b, x, y) in [
                (
                    ("LeftArm", "upperarm_l"),
                    ("LeftForeArm", "lowerarm_l"),
                    "l_shoulder",
                    "l_elbow",
                ),
                (
                    ("RightForeArm", "lowerarm_r"),
                    ("RightHand", "hand_r"),
                    "r_elbow",
                    "r_wrist",
                ),
                (
                    ("LeftUpLeg", "thigh_l"),
                    ("LeftLeg", "calf_l"),
                    "l_hip",
                    "l_knee",
                ),
            ] {
                let dir = |a: Vec3, b: Vec3| math::normalize3([0, 1, 2].map(|k| b[k] - a[k]));
                let want = dir(place(joint(a.0, a.1)), place(joint(b.0, b.1)));
                let have = dir(game(at(x)), game(at(y)));
                let dot: f32 = (0..3).map(|k| want[k] * have[k]).sum();
                assert!(
                    dot > 0.985,
                    "{what} frame {f}: {x} looks {have:?}, not {want:?}"
                );
            }
        }
    }
}

/// A clip that carries the character gives its way to the root bone.
#[test]
fn the_way_goes_to_the_root() {
    let skeleton = game_skeleton();
    let person = Person::new(Kind::Mixamo);
    let of = |travel: Travel| {
        let options = RetargetOptions {
            travel,
            ..Default::default()
        };
        walk(&person, &skeleton, &options)
    };
    let way = |done: &Retargeted, b: usize| {
        let t = &done.tracks[b].translations;
        t[30][2] - t[0][2]
    };
    let pelvis = bone(&skeleton, "m_pelvis");
    let hips = of(Travel::Hips);
    assert!(way(&hips, 0).abs() < 1e-4 && way(&hips, pelvis) > 0.6);
    for travel in [Travel::Even, Travel::Under] {
        let done = of(travel);
        assert!(
            (way(&done, 0) - way(&hips, pelvis)).abs() < 1e-3,
            "{travel:?}"
        );
        assert!(way(&done, pelvis).abs() < 1e-3, "{travel:?}");
        // The body goes the same way in the world.
        for f in [0, 11, 30] {
            let (a, b) = (
                world(&skeleton, &hips.tracks, f)[pelvis],
                world(&skeleton, &done.tracks, f)[pelvis],
            );
            assert!(distance(math::translation_of(&a), math::translation_of(&b)) < 1e-3);
        }
    }
    // An Unreal walk with root motion has it there by itself.
    let done = walk(
        &Person::new(Kind::Ue4),
        &skeleton,
        &RetargetOptions::default(),
    );
    assert!(way(&done, 0) > 0.6 && way(&done, pelvis).abs() < 1e-3);
}

/// Standing with the arms as the game binds them, every body stands in the
/// bind pose of the game; a T-pose stays a T-pose.
#[test]
fn standing_still_is_the_bind_pose() {
    let skeleton = game_skeleton();
    let bones: Vec<usize> = (0..skeleton.bones.len()).collect();
    let bind = skeleton.bind_globals();
    for person in people() {
        let person = Person {
            arms: 50.0,
            ..person
        };
        let mut still = person.walk(2, 0.0);
        for j in &mut still.joints {
            j.rotations = Some(vec![j.rest_rotation; 2]);
            j.translations = Some(vec![j.rest_translation; 2]);
        }
        let done = retarget(&still, &skeleton, &bones, &RetargetOptions::default()).unwrap();
        let now = world(&skeleton, &done.tracks, 1);
        for (b, name) in skeleton.bones.iter().enumerate() {
            let far = distance(
                math::translation_of(&now[b]),
                math::translation_of(&bind[b]),
            );
            assert!(
                far < 0.02,
                "{person:?}: {} is {far} away",
                name.display_name()
            );
        }
        let level = Person {
            arms: 0.0,
            ..person
        };
        let mut still = level.walk(2, 0.0);
        for j in &mut still.joints {
            j.rotations = Some(vec![j.rest_rotation; 2]);
            j.translations = Some(vec![j.rest_translation; 2]);
        }
        let done = retarget(&still, &skeleton, &bones, &RetargetOptions::default()).unwrap();
        let now = world(&skeleton, &done.tracks, 1);
        let height = |name: &str| now[bone(&skeleton, name)][13];
        assert!((height("l_wrist") - height("l_shoulder")).abs() < 0.01);
    }
}

/// Mixamo's "Without Skin" and Unreal's animation without a mesh: FBX without a
/// bind pose. The nodes stand as one: the clip comes out the same. Nodes in the
/// middle of a step are refused.
#[test]
fn clips_without_a_mesh_are_read() {
    use crate::scene::SideFiles;
    use crate::scene::fbx::{self, node};
    let bare = |scene: &crate::scene::Scene| {
        let bytes = fbx::write(scene).unwrap();
        let mut doc = node::parse(&bytes).unwrap();
        for top in &mut doc.nodes {
            if top.name == "Objects" {
                top.children
                    .retain(|o| !matches!(o.name.as_str(), "Pose" | "Geometry" | "Deformer"));
            }
        }
        let bytes = node::write_binary(&doc.nodes, doc.version);
        fbx::read(&bytes, &SideFiles::new(None)).unwrap()
    };
    let skeleton = game_skeleton();
    let bones: Vec<usize> = (0..skeleton.bones.len()).collect();
    for person in people() {
        let scene = person.walking(31, 1.4);
        let whole = fbx::read(&fbx::write(&scene).unwrap(), &SideFiles::new(None)).unwrap();
        let alone = bare(&scene);
        assert_eq!(alone.joints_without_bind.len(), alone.joints.len());
        let clip = |scene| {
            let clips = crate::import::anim::read_scene(scene).unwrap();
            retarget(&clips[0], &skeleton, &bones, &RetargetOptions::default()).unwrap()
        };
        let (want, have) = (clip(&whole), clip(&alone));
        assert!(have.warnings.iter().any(|w| w.contains("no bind pose")));
        assert!(!want.warnings.iter().any(|w| w.contains("no bind pose")));
        for (a, b) in want.tracks.iter().zip(&have.tracks) {
            for (p, q) in a.rotations.iter().zip(&b.rotations) {
                let dot: f32 = (0..4).map(|i| p[i] * q[i]).sum();
                assert!(dot.abs() > 0.9999, "{person:?}");
            }
        }
        let mut step = scene.clone();
        let tracks = step.clips[0].tracks.clone();
        for t in tracks {
            step.joints[t.joint].local = math::compose(t.translations[4], t.rotations[4], [1.0; 3]);
        }
        let error = crate::import::anim::read_scene(&bare(&step)).unwrap_err();
        assert!(error.to_string().contains("no bind pose"), "{error}");
    }
}

/// With the game (EARS_GF2_DIR): a body of every program becomes a model over
/// a jacket and its walk the clip people walk with, each one operation; the
/// clip carries the character as far as its legs step, on the ground.
#[test]
fn people_go_into_the_game() {
    use crate::anim_edit::{ImportAnimation, find_bank, find_clip, import_animation};
    use crate::export::gltf::AssetSource;
    use crate::game::{GameAssets, GameInstance};
    use crate::import::model::{self, ImportOptions};
    use crate::resource::anim::AnimBank;
    use crate::scene::play;
    use crate::workspace::Workspace;

    let Some(dir) = std::env::var_os("EARS_GF2_DIR") else {
        return;
    };
    let game = std::sync::Arc::new(GameInstance::open(dir).unwrap());
    let work = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(work.path())).unwrap();
    let (index, _) = game.build_index(|_| {});
    let mut assets = GameAssets::new(game.clone(), &index);
    let rigs = AssetSource::rigs(&mut assets).to_vec();

    let stream = game
        .find_stream("gf2/globalfolder/characters/allcharacters")
        .unwrap();
    let file = game.open_stream(stream).unwrap();
    let jacket = file
        .layout()
        .resources
        .iter()
        .position(|r| {
            r.header.type_id == crate::resource::mesh::TYPE_MESH && r.header.ids[3] == 0x2BFD_5FDB
        })
        .unwrap();
    let key: crate::workspace::ResourceKey = "gf2/globals_global:bnk:c0e2841d".parse().unwrap();
    let (bank_stream, bank_at) = find_bank(&game, &key).unwrap();
    let before = ws.current_data(&game, bank_stream, bank_at).unwrap();

    // The way of the root and the lowest place of the feet.
    let steps = |data: &[u8]| {
        let bank = AnimBank::parse(data).unwrap();
        let skeleton = crate::resource::anim::find_skeleton(&rigs, bank.skeleton).unwrap();
        let clip = &bank.clips[find_clip(&bank, "walk").unwrap()];
        let set = crate::resource::anim::bone_set(&rigs, clip.bone_set).unwrap();
        let tracks = clip.decode(data, set).unwrap();
        let frames = tracks[0].rotations.len();
        let poses: Vec<_> = (0..frames)
            .map(|f| play::globals(skeleton, &tracks, f))
            .collect();
        let way = poses[frames - 1][bone(skeleton, "m_root")][14]
            - poses[0][bone(skeleton, "m_root")][14];
        let low = ["l_ankle", "r_ankle"]
            .iter()
            .flat_map(|n| poses.iter().map(|p| p[bone(skeleton, n)][13]))
            .fold(f32::MAX, f32::min);
        (way, low, bank.clips.len())
    };
    let own = steps(&before);
    for kind in KINDS {
        let person = Person::new(kind);
        let scene = person.walking(31, 1.4);
        let file = work.path().join("person.fbx");
        std::fs::write(&file, crate::scene::fbx::write(&scene).unwrap()).unwrap();
        let body = crate::scene::read_file(&file).unwrap();
        let plan = model::plan(
            &game,
            &ws,
            &index,
            &mut assets,
            stream,
            jacket,
            &body,
            &ImportOptions::default(),
        )
        .unwrap();
        let rig = plan.summary.rig.as_ref().expect("a foreign skeleton");
        assert!(rig.fitted, "{kind:?}");
        // The body of a man of 1.8 m in the size of the game.
        let mesh = plan.preview().unwrap();
        let tall = mesh.aabb_max[1] - mesh.aabb_min[1];
        assert!((0.9..1.1).contains(&tall), "{kind:?}: {tall}");
        let mesh_before = ws.current_data(&game, stream, jacket).unwrap();
        let operation = plan.commit(&mut ws, &game).unwrap();
        assert!(operation.is_some());
        assert_ne!(ws.current_data(&game, stream, jacket).unwrap(), mesh_before);
        ws.undo().unwrap();
        assert_eq!(ws.current_data(&game, stream, jacket).unwrap(), mesh_before);

        let import: ImportAnimation =
            serde_json::from_value(serde_json::json!({ "file": file, "clip": "walk" })).unwrap();
        let done = import_animation(&game, &mut ws, &rigs, &key, &import, false).unwrap();
        assert!(done.summary.rig.as_ref().unwrap().fitted);
        let now = steps(&ws.current_data(&game, bank_stream, bank_at).unwrap());
        assert_eq!(now.2, own.2);
        assert!(own.0 > 1.0, "the clip of the game walks along its root");
        let way = 1.4 * done.summary.scale;
        assert!((now.0 - way).abs() < 0.02, "{kind:?}: {now:?} {way}");
        assert!((now.1 - own.1).abs() < 0.03, "{kind:?}: {now:?} {own:?}");
        ws.undo().unwrap();
        assert_eq!(
            ws.current_data(&game, bank_stream, bank_at).unwrap(),
            before
        );
    }
}

/// Writes the people as files for the checks by hand (Blender, the bench):
/// `PERSON_DIR=… cargo test -p doctor-toolkit --lib write_people -- --ignored`.
#[test]
#[ignore]
fn write_people() {
    let Some(dir) = std::env::var_os("PERSON_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    for (kind, name) in KINDS.into_iter().zip(["mixamo", "ue4", "ue5"]) {
        let person = Person {
            // As the programs do: a T-pose, the mannequins with the arms down.
            unit: 1.0,
            ..Person::new(kind)
        };
        let scene = person.walking(31, 1.4);
        std::fs::write(
            dir.join(format!("{name}.glb")),
            crate::export::gltf::write_glb(&scene).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.join(format!("{name}.fbx")),
            crate::scene::fbx::write(&scene).unwrap(),
        )
        .unwrap();
    }
}
