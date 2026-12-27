//! Which bone of the game a joint of another program's skeleton stands for.
//!
//! A file made on the game's skeleton names its joints as the game does. One
//! from Mixamo or Unreal Engine does not: [`resolve`] recognises the skeleton
//! by its joint names (`data/gf2/bone_maps.toml`), applies the map with the
//! author's own changes ([`BoneChoice`]) and says of every joint which bone it
//! drives or where its weights go ([`Mapping`]). Models
//! ([`crate::import::rig`]) and animations ([`super::retarget`]) use the same
//! map, so one file of the author serves both.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::hash::sdbm;
use crate::import::model::joint_hash;
use crate::resource::names::bone_names;
use crate::resource::rcb::Skeleton;
use crate::{Error, Result};

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// A map the toolkit comes with.
#[derive(Debug, Clone, Deserialize)]
pub struct KnownMap {
    pub id: String,
    pub name: String,
    /// The skeleton has one of these joints.
    #[serde(default)]
    any: Vec<String>,
    /// The skeleton has none of these.
    #[serde(default)]
    none: Vec<String>,
    /// Joint → bone of the game.
    pub bones: BTreeMap<String, String>,
}

/// The maps of `data/gf2/bone_maps.toml`.
pub fn known_maps() -> &'static [KnownMap] {
    #[derive(Deserialize)]
    struct File {
        map: Vec<KnownMap>,
    }
    static MAPS: OnceLock<Vec<KnownMap>> = OnceLock::new();
    MAPS.get_or_init(|| {
        toml::from_str::<File>(include_str!("../../../../data/gf2/bone_maps.toml"))
            .expect("data/gf2/bone_maps.toml")
            .map
    })
}

/// The bones a joint can be given to, for a choice: those of the maps, then
/// what the game's people have besides.
pub fn bone_list() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    let of_maps = known_maps()
        .iter()
        .rev()
        .flat_map(|m| m.bones.values())
        .map(String::as_str);
    let others = [
        "m_hat",
        "l_weapon",
        "r_weapon",
        "l_elbowtwist",
        "r_elbowtwist",
    ];
    for bone in of_maps.chain(others) {
        if !out.contains(&bone) {
            out.push(bone);
        }
    }
    out
}

/// The bones a body cannot do without: a skeleton with eight of them is a
/// person.
const CORE: [&str; 14] = [
    "m_pelvis",
    "m_neck2",
    "l_hip",
    "r_hip",
    "l_knee",
    "r_knee",
    "l_ankle",
    "r_ankle",
    "l_shoulder",
    "r_shoulder",
    "l_elbow",
    "r_elbow",
    "l_wrist",
    "r_wrist",
];
const CORE_NEEDED: usize = 8;

/// The spine from the hips to the head: weights of a joint between two of
/// these go to both.
pub(crate) const SPINE: [&str; 5] = ["m_pelvis", "m_lumbar", "m_thoracic", "m_neck1", "m_neck2"];

/// Whether a model is moved into the bind pose of the game.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Pose {
    /// Moved when the skeleton is not the game's.
    #[default]
    Auto,
    /// Moved, also a model on bones named as the game's (made in another
    /// pose or for another height).
    Fit,
    /// The vertices are used where they are.
    Keep,
}

impl Pose {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Fit, Self::Keep];

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Fit => "fit",
            Self::Keep => "keep",
        }
    }
}

impl std::str::FromStr for Pose {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| {
                invalid(format!(
                    "`{s}`: the pose is auto (another skeleton is moved into the pose of the \
                     game), fit (always) or keep (never)"
                ))
            })
    }
}

/// How the joints of a file are given to the bones of the game. The default
/// recognises the skeleton by itself.
#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct BoneChoice {
    /// `auto` (or empty): recognise Mixamo and Unreal Engine skeletons;
    /// `none`: only joints named as the game's bones; `mixamo`, `ue4`,
    /// `ue5`; or the path of a bone map file.
    pub map: String,
    /// Joint of the file → bone of the game, before the map; an empty bone
    /// folds the joint into the one above it.
    pub bones: BTreeMap<String, String>,
    /// Whether a model is moved into the bind pose of the game.
    pub pose: Pose,
}

impl BoneChoice {
    pub fn is_default(&self) -> bool {
        (self.map.is_empty() || self.map.eq_ignore_ascii_case("auto"))
            && self.bones.is_empty()
            && self.pose == Pose::Auto
    }

    /// Adds `JOINT=BONE` of the command line.
    pub fn assign(&mut self, text: &str) -> Result<()> {
        let (joint, bone) = text.split_once('=').ok_or_else(|| {
            invalid(format!(
                "`{text}`: write JOINT=BONE, or JOINT= to fold the joint into the one above it"
            ))
        })?;
        self.bones
            .insert(joint.trim().to_owned(), bone.trim().to_owned());
        Ok(())
    }
}

/// A bone map in a file: what the author saves and gives to another import.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BoneMap {
    /// Version of the file, 1.
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub name: String,
    /// Joint → bone of the game; empty: folded into the joint above.
    pub bones: BTreeMap<String, String>,
}

impl BoneMap {
    pub const VERSION: u32 = 1;

    /// Reads a map: TOML as [`Self::save`] writes it, the same as JSON, or a
    /// plain JSON object of names (either way round: `{"m_pelvis": "Hips"}`,
    /// `{"Hips": "m_pelvis"}`).
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| Error::io(path, e))?;
        Self::parse(&text).map_err(|e| invalid(format!("{}: {e}", path.display())))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let map: Self = if text.trim_start().starts_with('{') {
            let value: serde_json::Value =
                serde_json::from_str(text).map_err(|e| invalid(format!("not a bone map: {e}")))?;
            if value.get("bones").is_some_and(|b| b.is_object()) {
                serde_json::from_value(value)
                    .map_err(|e| invalid(format!("not a bone map: {e}")))?
            } else {
                let names: BTreeMap<String, String> = serde_json::from_value(value)
                    .map_err(|e| invalid(format!("not a JSON object of names: {e}")))?;
                Self::of_names(names)
            }
        } else {
            toml::from_str(text).map_err(|e| {
                invalid(format!(
                    "not a bone map (a `[bones]` table of `joint = \"bone\"`): {e}"
                ))
            })?
        };
        if map.version > Self::VERSION {
            return Err(invalid(format!(
                "the bone map has version {}, this toolkit reads version {}: update it",
                map.version,
                Self::VERSION
            )));
        }
        if map.bones.is_empty() {
            return Err(invalid("the bone map names no joint"));
        }
        for (joint, bone) in &map.bones {
            bone_hash(bone).map_err(|e| invalid(format!("joint `{joint}`: {e}")))?;
        }
        Ok(map)
    }

    /// Names in pairs, the bone of the game on either side.
    pub fn of_names(names: impl IntoIterator<Item = (String, String)>) -> Self {
        let bones = names
            .into_iter()
            .map(|(a, b)| {
                if is_game_name(&a) && !is_game_name(&b) {
                    (b, a)
                } else {
                    (a, b)
                }
            })
            .collect();
        Self {
            version: Self::VERSION,
            name: String::new(),
            bones,
        }
    }

    pub fn text(&self) -> Result<String> {
        let body = toml::to_string_pretty(self)
            .map_err(|e| invalid(format!("cannot write the bone map: {e}")))?;
        Ok(format!(
            "# Bone map of Doctor Toolkit: joint of the file = \"bone of the game\".\n\
             # An empty bone folds the joint into the one above it.\n{body}"
        ))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.text()?).map_err(|e| Error::io(path, e))
    }
}

/// Whether `name` is that of a bone of the game.
fn is_game_name(name: &str) -> bool {
    let name = super::retarget::match_name(name);
    bone_names().get(joint_hash(&name)).is_some() || hex(&name).is_some()
}

fn hex(name: &str) -> Option<u32> {
    let digits = name.strip_prefix('_').unwrap_or(name);
    (digits.len() == 8)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

/// The hash of a bone of the game by name or by its eight digits; `None` for
/// an empty name.
fn bone_hash(name: &str) -> Result<Option<u32>> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if !is_game_name(name) {
        return Err(invalid(format!(
            "`{name}` is not a bone of the game (names are in data/gf2/bone_names.txt, \
             m_pelvis or l_wrist for example)"
        )));
    }
    Ok(Some(joint_hash(&super::retarget::match_name(name))))
}

/// The name of a joint as maps have it: lower case, without a namespace,
/// without what Mixamo (`mixamorig7:`, `mixamorig_`) and Blender (`.001`) add.
pub fn joint_key(name: &str) -> String {
    let name = super::retarget::match_name(name);
    let name = match name.strip_prefix("mixamorig") {
        Some(rest) => {
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            rest.strip_prefix('_').unwrap_or(rest)
        }
        None => &name,
    };
    match name.rsplit_once('.') {
        Some((stem, digits)) if digits.len() == 3 && digits.bytes().all(|b| b.is_ascii_digit()) => {
            stem.to_owned()
        }
        _ => name.to_owned(),
    }
}

/// Where the map of a file comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The joints are named as the bones of the game.
    Game,
    /// A map of the toolkit.
    Known(&'static str),
    /// A map file of the author.
    File(String),
    /// Only the author's own assignments.
    Given,
}

/// The joints of a file on the bones of the game.
#[derive(Debug, Clone, PartialEq)]
pub struct Mapping {
    pub origin: Origin,
    /// What the skeleton is called.
    pub name: String,
    /// Bone name hash per joint; `None`: the joint is folded.
    pub bones: Vec<Option<u32>>,
    /// Joints the author assigned himself.
    pub given: Vec<bool>,
    parents: Vec<Option<usize>>,
    names: Vec<String>,
}

/// Recognises the skeleton of `joints` (name, parent) and gives its joints to
/// bones. `Ok(None)`: nothing to do — the joints are taken by the game's own
/// names, as before, and nothing says otherwise.
pub fn resolve(joints: &[(&str, Option<usize>)], choice: &BoneChoice) -> Result<Option<Mapping>> {
    let keys: Vec<String> = joints.iter().map(|(n, _)| joint_key(n)).collect();
    let own: Vec<Option<u32>> = joints
        .iter()
        .map(|(n, _)| is_game_name(n).then(|| joint_hash(&super::retarget::match_name(n))))
        .collect();
    let wanted = choice.map.trim();
    let auto = wanted.is_empty() || wanted.eq_ignore_ascii_case("auto");
    let persons = |bones: &[Option<u32>]| {
        CORE.iter()
            .filter(|c| bones.contains(&Some(sdbm(c.as_bytes()))))
            .count()
    };
    let known = |id: &str| known_maps().iter().find(|m| m.id.eq_ignore_ascii_case(id));
    let mut file: Option<BTreeMap<String, String>> = None;
    let mut name = String::new();
    let origin = if auto {
        if persons(&own) >= CORE_NEEDED {
            Some(Origin::Game)
        } else {
            recognise(&keys).map(|m| {
                name = m.name.clone();
                Origin::Known(&m.id)
            })
        }
    } else if wanted.eq_ignore_ascii_case("none") {
        None
    } else if let Some(m) = known(wanted) {
        name = m.name.clone();
        Some(Origin::Known(&m.id))
    } else {
        let path = Path::new(wanted);
        if !path.is_file() {
            return Err(invalid(format!(
                "`{wanted}` is neither a known bone map (auto, none, {}) nor a file",
                known_maps()
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let map = BoneMap::load(path)?;
        name = if map.name.is_empty() {
            path.file_stem()
                .map_or(String::new(), |s| s.to_string_lossy().into_owned())
        } else {
            map.name
        };
        file = Some(map.bones);
        Some(Origin::File(wanted.to_owned()))
    };
    let origin = match origin {
        Some(origin) => origin,
        None if choice.bones.is_empty() => return Ok(None),
        None => Origin::Given,
    };
    let mut bones: Vec<Option<u32>> = vec![None; joints.len()];
    let mut settled = vec![false; joints.len()];
    let entries: Vec<(String, Option<u32>)> = match (&origin, &file) {
        (Origin::Known(id), _) => known(id)
            .into_iter()
            .flat_map(|m| &m.bones)
            .map(|(j, b)| Ok((joint_key(j), bone_hash(b)?)))
            .collect::<Result<_>>()?,
        (_, Some(file)) => file
            .iter()
            .map(|(j, b)| Ok((joint_key(j), bone_hash(b)?)))
            .collect::<Result<_>>()?,
        _ => Vec::new(),
    };
    let mut found = 0;
    for (j, key) in keys.iter().enumerate() {
        let Some((_, bone)) = entries.iter().find(|(k, _)| k == key) else {
            continue;
        };
        found += 1;
        settled[j] = true;
        // The first of two joints with one name.
        if bone.is_none_or(|b| !bones.contains(&Some(b))) {
            bones[j] = *bone;
        }
    }
    if !entries.is_empty() && found == 0 {
        return Err(invalid(format!(
            "none of the {} joints of the file is in the bone map `{name}` (the file has {}…)",
            joints.len(),
            joints
                .iter()
                .take(5)
                .map(|(n, _)| *n)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    for j in 0..joints.len() {
        if !settled[j] && own[j].is_some_and(|b| !bones.contains(&Some(b))) {
            bones[j] = own[j];
        }
    }
    let mut given = vec![false; joints.len()];
    for (joint, bone) in &choice.bones {
        let key = joint_key(joint);
        let j = joints
            .iter()
            .position(|(n, _)| n == joint)
            .or_else(|| keys.iter().position(|k| *k == key))
            .ok_or_else(|| {
                invalid(format!(
                    "the file has no joint `{joint}` to give a bone to; its joints are {}",
                    list(joints.iter().map(|(n, _)| *n), 12)
                ))
            })?;
        let bone = bone_hash(bone)?;
        if let Some(b) = bone {
            for other in bones.iter_mut().filter(|o| **o == Some(b)) {
                *other = None;
            }
        }
        bones[j] = bone;
        given[j] = true;
    }
    Ok(Some(Mapping {
        origin,
        name,
        bones,
        given,
        parents: joints.iter().map(|(_, p)| *p).collect(),
        names: joints.iter().map(|(n, _)| (*n).to_owned()).collect(),
    }))
}

/// Up to `most` names, and how many more.
pub(crate) fn list<'a>(names: impl Iterator<Item = &'a str>, most: usize) -> String {
    let names: Vec<&str> = names.collect();
    let mut out = names[..names.len().min(most)].join(", ");
    if names.len() > most {
        out += &format!(" and {} more", names.len() - most);
    }
    out
}

/// The known map most of whose core joints the file has.
fn recognise(keys: &[String]) -> Option<&'static KnownMap> {
    let has = |joint: &String| keys.contains(&joint_key(joint));
    known_maps()
        .iter()
        .filter(|m| (m.any.is_empty() || m.any.iter().any(has)) && !m.none.iter().any(has))
        .map(|m| {
            let core = m
                .bones
                .iter()
                .filter(|(j, b)| CORE.contains(&b.as_str()) && has(j))
                .count();
            (core, m)
        })
        .filter(|(core, _)| *core >= CORE_NEEDED)
        .max_by_key(|(core, _)| *core)
        .map(|(_, m)| m)
}

/// Where the weights of a joint go: bones of the skeleton and their shares.
pub type Shares = Vec<(usize, f32)>;

impl Mapping {
    /// Whether the joints come from another program than the game's.
    pub fn foreign(&self) -> bool {
        self.origin != Origin::Game
    }

    /// The bone of `skeleton` per joint. A bone the author named and the
    /// skeleton lacks is an error; one of a map is left out.
    pub fn on(&self, skeleton: &Skeleton) -> Result<Vec<Option<usize>>> {
        self.bones
            .iter()
            .enumerate()
            .map(|(j, bone)| {
                let Some(hash) = bone else { return Ok(None) };
                let at = skeleton.bones.iter().position(|b| b.hash == *hash);
                if at.is_none() && self.given[j] {
                    return Err(invalid(format!(
                        "joint `{}`: skeleton `{}` has no bone {}",
                        self.names[j],
                        skeleton.name,
                        bone_names()
                            .get(*hash)
                            .map_or_else(|| format!("{hash:08x}"), str::to_owned)
                    )));
                }
                Ok(at)
            })
            .collect()
    }

    /// Where the weights of every joint go. `at` are the joints' places in the
    /// bind pose, `on` is [`Self::on`].
    pub fn shares(
        &self,
        skeleton: &Skeleton,
        on: &[Option<usize>],
        at: &[[f32; 3]],
    ) -> Vec<Shares> {
        let index = |name: &str| {
            let hash = sdbm(name.as_bytes());
            skeleton.bones.iter().position(|b| b.hash == hash)
        };
        let spine: Vec<usize> = SPINE.iter().filter_map(|n| index(n)).collect();
        // Nothing of a body stays behind at the root of the scene.
        let (root, pelvis) = (index("m_root"), index("m_pelvis"));
        let body = |b: usize| match pelvis {
            Some(p) if Some(b) == root => p,
            _ => b,
        };
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); on.len()];
        for (j, p) in self.parents.iter().enumerate() {
            if let Some(p) = *p {
                children[p].push(j);
            }
        }
        let below = |j: usize, wanted: &dyn Fn(usize) -> bool| -> Option<(usize, usize)> {
            let mut front = children[j].clone();
            let mut guard = 0;
            while !front.is_empty() && guard <= on.len() {
                guard += 1;
                if let Some(&c) = front.iter().find(|&&c| on[c].is_some_and(wanted)) {
                    return Some((c, on[c]?));
                }
                front = front
                    .iter()
                    .filter(|&&c| on[c].is_none())
                    .flat_map(|&c| children[c].iter().copied())
                    .collect();
            }
            None
        };
        let distance = |a: usize, b: usize| -> f32 {
            (0..3)
                .map(|k| (at[a][k] - at[b][k]).powi(2))
                .sum::<f32>()
                .sqrt()
        };
        (0..on.len())
            .map(|j| {
                if let Some(b) = on[j] {
                    return vec![(body(b), 1.0)];
                }
                let mut above = self.parents[j];
                let mut guard = 0;
                while let Some(p) = above.filter(|&p| on[p].is_none() && guard <= on.len()) {
                    above = self.parents[p];
                    guard += 1;
                }
                let Some((a, bone)) = above.and_then(|a| Some((a, body(on[a]?)))) else {
                    // Above everything the map knows.
                    let first = below(j, &|_| true)
                        .map(|(_, b)| b)
                        .or(pelvis)
                        .or_else(|| on.iter().flatten().next().copied());
                    return first.map_or(Vec::new(), |b| vec![(body(b), 1.0)]);
                };
                if spine.contains(&bone)
                    && let Some((d, next)) = below(j, &|b| spine.contains(&b))
                {
                    let (up, down) = (distance(a, j), distance(j, d));
                    let t = if up + down > 1e-6 {
                        up / (up + down)
                    } else {
                        0.5
                    };
                    if t > 0.02 && t < 0.98 {
                        return vec![(bone, 1.0 - t), (next, t)];
                    }
                    return vec![(if t < 0.5 { bone } else { next }, 1.0)];
                }
                vec![(bone, 1.0)]
            })
            .collect()
    }

    /// The whole map as a file, folded joints included.
    pub fn to_file(&self) -> BoneMap {
        BoneMap {
            version: BoneMap::VERSION,
            name: self.name.clone(),
            bones: self
                .names
                .iter()
                .zip(&self.bones)
                .map(|(n, b)| {
                    let bone = b.map_or(String::new(), |b| {
                        bone_names()
                            .get(b)
                            .map_or_else(|| format!("{b:08x}"), str::to_owned)
                    });
                    (n.clone(), bone)
                })
                .collect(),
        }
    }

    /// What became of every joint, for the plan. `weighted`: joints whose
    /// weights the model uses.
    pub fn rows(
        &self,
        skeleton: &Skeleton,
        on: &[Option<usize>],
        shares: &[Shares],
        weighted: &[bool],
    ) -> Vec<JointRow> {
        let name = |b: usize| skeleton.bones[b].display_name();
        (0..on.len())
            .map(|j| JointRow {
                joint: self.names[j].clone(),
                bone: on[j].map(name),
                folded: if on[j].is_some() {
                    Vec::new()
                } else {
                    shares[j]
                        .iter()
                        .map(|&(b, share)| {
                            if shares[j].len() == 1 {
                                name(b)
                            } else {
                                format!("{} {:.0} %", name(b), share * 100.0)
                            }
                        })
                        .collect()
                },
                used: weighted.get(j).copied().unwrap_or(false),
                given: self.given[j],
            })
            .collect()
    }
}

/// One joint of the file in a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointRow {
    pub joint: String,
    /// The bone of the game it drives.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bone: Option<String>,
    /// Else the bones its weights go to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folded: Vec<String>,
    /// Whether the model has weights on it, or the animation moves it.
    pub used: bool,
    /// The author assigned it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub given: bool,
}

/// The skeleton of a file as the import understood it: the same for models
/// and animations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RigReport {
    /// `game`, `mixamo`, `ue4`, `ue5`, `file` or `own`.
    pub map: String,
    /// The skeleton in words.
    pub name: String,
    /// Every joint of the file.
    pub joints: Vec<JointRow>,
    /// Whether the vertices (the motion) were moved to the proportions and the
    /// bind pose of the game.
    pub fitted: bool,
    /// Size of the game's body against the file's.
    pub scale: f32,
    /// The turn that stands the model upright and facing as the game's do, in
    /// words; empty when it already does.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub turned: String,
}

impl RigReport {
    /// `(mapped, folded with weights or motion)`.
    pub fn counts(&self) -> (usize, usize) {
        (
            self.joints.iter().filter(|j| j.bone.is_some()).count(),
            self.joints
                .iter()
                .filter(|j| j.bone.is_none() && j.used)
                .count(),
        )
    }

    /// The map as a file ([`BoneMap::save`]).
    pub fn to_file(&self) -> BoneMap {
        BoneMap {
            version: BoneMap::VERSION,
            name: self.name.clone(),
            bones: self
                .joints
                .iter()
                .map(|j| (j.joint.clone(), j.bone.clone().unwrap_or_default()))
                .collect(),
        }
    }

    /// The lines of a printed plan.
    pub fn lines(&self) -> Vec<String> {
        let (mapped, folded) = self.counts();
        let mut out = vec![format!(
            "skeleton of the file: {}; {mapped} joint(s) drive bones, {folded} more are folded",
            self.name
        )];
        if self.fitted {
            let turned = if self.turned.is_empty() {
                String::new()
            } else {
                format!(", {}", self.turned)
            };
            out.push(format!(
                "moved to the pose and proportions of the game: scale {:.4}{turned}",
                self.scale
            ));
        }
        for j in &self.joints {
            match &j.bone {
                Some(b) => out.push(format!(
                    "  {} → {b}{}",
                    j.joint,
                    if j.given { " (given)" } else { "" }
                )),
                None if j.used || j.given => out.push(format!(
                    "  {} folded into {}{}",
                    j.joint,
                    j.folded.join(" + "),
                    if j.given { " (given)" } else { "" }
                )),
                None => {}
            }
        }
        out
    }
}

impl Origin {
    /// [`RigReport::map`].
    pub fn id(&self) -> &str {
        match self {
            Self::Game => "game",
            Self::Known(id) => id,
            Self::File(_) => "file",
            Self::Given => "own",
        }
    }
}
