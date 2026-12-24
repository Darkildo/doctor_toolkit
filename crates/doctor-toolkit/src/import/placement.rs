//! How the model of a file stands in the game: which axis is up, how large
//! it is and which point of it is the origin of the object. The import shows
//! the size next to the model being replaced ([`Sizes`]).
//!
//! A `.glb` of Blender needs none of it. A file made in centimetres or
//! inches, with Z up, or modelled away from the origin does.

use serde::{Deserialize, Serialize};

use crate::resource::rcb::Mat4;
use crate::scene::math;
use crate::scene::{Scene, ScenePart};
use crate::{Error, Result};

/// The lower and the upper corner of a box, in metres.
pub type Bounds = ([f32; 3], [f32; 3]);

/// The axis of the file that points up; the game's is Y.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum UpAxis {
    #[default]
    Y,
    Z,
}

/// The point of the file's model that becomes the origin of the object.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Pivot {
    /// The origin of the file.
    #[default]
    File,
    /// The middle of the bottom.
    Base,
    /// The middle.
    Center,
    /// The middle of the bottom goes where the game's model has it.
    Model,
}

impl Pivot {
    pub const ALL: [Self; 4] = [Self::File, Self::Base, Self::Center, Self::Model];

    pub fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Base => "base",
            Self::Center => "center",
            Self::Model => "model",
        }
    }
}

impl std::str::FromStr for Pivot {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "`{s}`: the pivot is file (the origin of the file), base (the middle of the \
                     bottom), center or model (where the game's model stands)"
                ))
            })
    }
}

impl std::str::FromStr for UpAxis {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "y" => Ok(Self::Y),
            "z" => Ok(Self::Z),
            _ => Err(Error::InvalidArgument(format!(
                "`{s}`: the axis that is up is y or z"
            ))),
        }
    }
}

/// See the module documentation. The default changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Placement {
    /// The axis of the file that is up.
    pub up: UpAxis,
    /// Turn about the vertical, in degrees, counterclockwise from above.
    pub turn: f32,
    /// Size of the model against the file: 0.01 for a file in centimetres.
    pub scale: f32,
    pub pivot: Pivot,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            up: UpAxis::Y,
            turn: 0.0,
            scale: 1.0,
            pivot: Pivot::File,
        }
    }
}

impl Placement {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The matrix without the pivot.
    fn turned(&self) -> Mat4 {
        let up = match self.up {
            UpAxis::Y => 0.0,
            UpAxis::Z => -90f32,
        };
        let turn = math::quat_mul(
            math::axis_quat(1, self.turn.to_radians()),
            math::axis_quat(0, up.to_radians()),
        );
        math::compose([0.0; 3], turn, [self.scale; 3])
    }

    /// Moves `scene` as asked. `seen` picks the parts that are the model
    /// (not collision, not left out), `model` is the box of the game's model.
    pub fn apply(
        &self,
        scene: &mut Scene,
        seen: impl Fn(usize) -> bool,
        model: Option<Bounds>,
    ) -> Result<()> {
        if self.is_default() {
            return Ok(());
        }
        if !(self.scale.is_finite() && self.scale > 0.0) || !self.turn.is_finite() {
            return Err(Error::InvalidArgument(format!(
                "scale {}: it is a number above zero",
                self.scale
            )));
        }
        if scene.is_skinned() && self.pivot != Pivot::File {
            return Err(Error::InvalidArgument(
                "a model with bones stands on the skeleton of the game: its pivot stays the \
                 origin of the file"
                    .into(),
            ));
        }
        let mut matrix = self.turned();
        for part in &mut scene.parts {
            math::transform_geometry(&matrix, &mut part.geometry);
        }
        if let Some((low, high)) = bounds(&scene.parts, &seen) {
            let middle = [0, 1, 2].map(|k| (low[k] + high[k]) / 2.0);
            let base = [middle[0], low[1], middle[2]];
            let shift = match (self.pivot, model) {
                (Pivot::File, _) => [0.0; 3],
                (Pivot::Center, _) => middle.map(|v| -v),
                (Pivot::Model, Some((l, h))) => [
                    (l[0] + h[0]) / 2.0 - base[0],
                    l[1] - base[1],
                    (l[2] + h[2]) / 2.0 - base[2],
                ],
                (Pivot::Base | Pivot::Model, _) => base.map(|v| -v),
            };
            if shift != [0.0; 3] {
                let moved = math::translation(shift);
                for part in &mut scene.parts {
                    math::transform_geometry(&moved, &mut part.geometry);
                }
                matrix = math::multiply(&moved, &matrix);
            }
        }
        let back = math::invert(&matrix);
        for joint in &mut scene.joints {
            if joint.parent.is_none() {
                joint.local = math::multiply(&matrix, &joint.local);
            }
            joint.inverse_bind = math::multiply(&joint.inverse_bind, &back);
        }
        Ok(())
    }
}

/// The box around the parts `seen` picks.
pub fn bounds(parts: &[ScenePart], seen: impl Fn(usize) -> bool) -> Option<Bounds> {
    of_points(
        parts
            .iter()
            .enumerate()
            .filter(|(i, _)| seen(*i))
            .flat_map(|(_, p)| p.geometry.positions.iter().copied()),
    )
}

/// The box around `points`.
pub fn of_points(points: impl Iterator<Item = [f32; 3]>) -> Option<Bounds> {
    points.fold(None, |all, p| {
        let (mut low, mut high) = all.unwrap_or((p, p));
        for k in 0..3 {
            low[k] = low[k].min(p[k]);
            high[k] = high[k].max(p[k]);
        }
        Some((low, high))
    })
}

/// The model of the file, as it is placed, next to the game's.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Sizes {
    /// Lower and upper corner, in metres, from the origin of the object.
    pub new: Bounds,
    pub old: Bounds,
    /// A scale that would make the two alike, when their sizes are far apart
    /// and a usual difference of units explains it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_scale: Option<f32>,
}

/// Units a file can be in, as the scale to metres (or from them).
const UNITS: [f32; 6] = [0.01, 0.001, 0.0254, 0.3048, 100.0, 39.370_08];
/// Sizes that far apart are worth a word.
const FAR_APART: f32 = 5.0;

impl Sizes {
    pub fn of(new: Bounds, old: Bounds) -> Self {
        let ratio = extent(&old) / extent(&new).max(1e-6);
        let off = |scale: f32| (ratio / scale).ln().abs();
        let suggested_scale = (!(1.0 / FAR_APART..=FAR_APART).contains(&ratio) && ratio > 0.0)
            .then(|| {
                UNITS
                    .into_iter()
                    .min_by(|a, b| off(*a).total_cmp(&off(*b)))
                    .filter(|&s| off(s) < 2f32.ln())
            })
            .flatten();
        Self {
            new,
            old,
            suggested_scale,
        }
    }

    /// What is odd about the two, for the author.
    pub fn warning(&self) -> Option<String> {
        let ratio = extent(&self.new) / extent(&self.old).max(1e-6);
        let far = !(1.0 / FAR_APART..=FAR_APART).contains(&ratio);
        let away = {
            // The boxes are further from each other than either is large.
            let gap = (0..3)
                .map(|k| {
                    (self.new.0[k] - self.old.1[k])
                        .max(self.old.0[k] - self.new.1[k])
                        .max(0.0)
                })
                .fold(0f32, f32::max);
            gap > extent(&self.new).max(extent(&self.old))
        };
        let sizes = format!(
            "the model of the file is {}, the game's is {}",
            size_text(&self.new),
            size_text(&self.old)
        );
        match (far, away, self.suggested_scale) {
            (true, _, Some(scale)) => Some(format!(
                "{sizes}: the file seems to be in other units, scale {scale} would make them alike"
            )),
            (true, _, None) => Some(format!("{sizes}: is the scale right?")),
            (false, true, _) => Some(format!(
                "{sizes}, and it stands away from where the game's is: set the pivot to `model` \
                 or `base` if that is not meant"
            )),
            _ => None,
        }
    }
}

/// The longest side of a box.
fn extent(b: &Bounds) -> f32 {
    (0..3).map(|k| b.1[k] - b.0[k]).fold(0.0, f32::max)
}

/// Width × height × depth in metres.
pub fn size_text(b: &Bounds) -> String {
    let side = |k: usize| {
        let v = b.1[k] - b.0[k];
        if v >= 10.0 {
            format!("{v:.1}")
        } else {
            format!("{v:.2}")
        }
    };
    format!("{} × {} × {} m", side(0), side(1), side(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::mesh_build::PartGeometry;
    use crate::scene::SceneJoint;

    /// A box of 1 × 2 × 3 with a corner at (1, 1, 1).
    fn scene() -> Scene {
        Scene {
            parts: vec![ScenePart {
                name: "box".into(),
                object: "box".into(),
                material: None,
                geometry: PartGeometry {
                    positions: vec![[1.0, 1.0, 1.0], [2.0, 3.0, 4.0]],
                    normals: Some(vec![[0.0, 0.0, 1.0]; 2]),
                    ..Default::default()
                },
            }],
            ..Default::default()
        }
    }

    fn near(a: Bounds, b: Bounds) {
        for k in 0..3 {
            assert!(
                (a.0[k] - b.0[k]).abs() < 1e-4 && (a.1[k] - b.1[k]).abs() < 1e-4,
                "{a:?} {b:?}"
            );
        }
    }

    fn placed(p: Placement, model: Option<Bounds>) -> Scene {
        let mut s = scene();
        p.apply(&mut s, |_| true, model).unwrap();
        s
    }

    #[test]
    fn axes_scale_and_pivot() {
        let of = |s: &Scene| bounds(&s.parts, |_| true).unwrap();
        let z_up = placed(
            Placement {
                up: UpAxis::Z,
                scale: 0.5,
                ..Default::default()
            },
            None,
        );
        // What was up (z) is up (y); the size halves.
        near(of(&z_up), ([0.5, 0.5, -1.5], [1.0, 2.0, -0.5]));
        let n = z_up.parts[0].geometry.normals.as_ref().unwrap()[0];
        assert!((n[1] - 1.0).abs() < 1e-4, "{n:?}");
        let pivot = |pivot| Placement {
            pivot,
            ..Default::default()
        };
        near(
            of(&placed(pivot(Pivot::Base), None)),
            ([-0.5, 0.0, -1.5], [0.5, 2.0, 1.5]),
        );
        near(
            of(&placed(pivot(Pivot::Center), None)),
            ([-0.5, -1.0, -1.5], [0.5, 1.0, 1.5]),
        );
        let game = ([9.0, -1.0, 9.0], [11.0, 7.0, 11.0]);
        near(
            of(&placed(pivot(Pivot::Model), Some(game))),
            ([9.5, -1.0, 8.5], [10.5, 1.0, 11.5]),
        );
        let turned = placed(
            Placement {
                turn: 90.0,
                ..Default::default()
            },
            None,
        );
        near(of(&turned), ([1.0, 1.0, -2.0], [4.0, 3.0, -1.0]));
    }

    #[test]
    fn bones_follow_the_model_and_keep_their_pivot() {
        let mut s = scene();
        s.parts[0].geometry.skin = Some(vec![([0; 4], [1.0, 0.0, 0.0, 0.0]); 2]);
        let place = math::translation([0.0, 100.0, 0.0]);
        s.joints.push(SceneJoint {
            name: "Hips".into(),
            parent: None,
            local: place,
            inverse_bind: math::invert(&place),
        });
        let small = Placement {
            scale: 0.01,
            ..Default::default()
        };
        small.apply(&mut s, |_| true, None).unwrap();
        let at = math::translation_of(&s.joints[0].local);
        assert!((at[1] - 1.0).abs() < 1e-5, "{at:?}");
        let bind = math::translation_of(&math::invert(&s.joints[0].inverse_bind));
        assert!((bind[1] - 1.0).abs() < 1e-4, "{bind:?}");
        let e = Placement {
            pivot: Pivot::Base,
            ..Default::default()
        }
        .apply(&mut s, |_| true, None)
        .unwrap_err();
        assert!(e.to_string().contains("skeleton"), "{e}");
        assert!(
            Placement {
                scale: 0.0,
                ..Default::default()
            }
            .apply(&mut scene(), |_| true, None)
            .is_err()
        );
    }

    #[test]
    fn a_file_in_centimetres_is_noticed() {
        let game = ([-0.5, 0.0, -0.5], [0.5, 1.8, 0.5]);
        let big = ([-45.0, 0.0, -40.0], [45.0, 170.0, 40.0]);
        let sizes = Sizes::of(big, game);
        assert_eq!(sizes.suggested_scale, Some(0.01));
        let text = sizes.warning().unwrap();
        assert!(text.contains("170.0") && text.contains("0.01"), "{text}");
        let alike = Sizes::of(([-1.0, 0.0, -1.0], [1.0, 1.5, 1.0]), game);
        assert_eq!((alike.suggested_scale, alike.warning()), (None, None));
        let away = Sizes::of(([20.0, 0.0, 0.0], [21.0, 2.0, 1.0]), game);
        assert!(away.warning().unwrap().contains("pivot"));
        // Half a kilometre: no unit explains it.
        let odd = Sizes::of(([0.0; 3], [18.0, 9.0, 9.0]), game);
        assert!(odd.suggested_scale.is_none() && odd.warning().is_some());
    }
}
