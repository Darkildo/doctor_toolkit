//! A model shown with a clip of the game: the clips of the bank people walk
//! with, and the matrices that move the vertices of a model by one.

use crate::game::GameInstance;
use crate::resource::anim::{AnimBank, BoneTrack, TYPE_BNK, bone_set, find_skeleton};
use crate::resource::rcb::{Mat4, Rig, Skeleton};
use crate::scene::math;
use crate::{Error, Result};

/// The stream whose banks hold the clips every level has.
pub const STREAM: &str = "gf2/globals_global";

/// The clips of one bank, to be shown on a model.
pub struct GameClips {
    data: Vec<u8>,
    bank: AnimBank,
    skeleton: Skeleton,
    sets: Vec<Option<Vec<usize>>>,
}

impl GameClips {
    /// The bank of [`STREAM`] with the most clips for a skeleton with the
    /// bones of `skeleton`: that of people for a person.
    pub fn of(game: &GameInstance, rigs: &[Rig], skeleton: &Skeleton) -> Result<Self> {
        let none = || Error::InvalidArgument("the game has no clips for this skeleton".into());
        let stream = game.find_stream(STREAM).ok_or_else(none)?;
        let file = game.open_stream(stream)?;
        let mut best: Option<(usize, Self)> = None;
        for (i, r) in file.layout().resources.iter().enumerate() {
            if r.header.type_id != TYPE_BNK {
                continue;
            }
            let data = file.resource_data(i)?;
            let Ok(bank) = AnimBank::parse(&data) else {
                continue;
            };
            let Some(own) = find_skeleton(rigs, bank.skeleton) else {
                continue;
            };
            let fits = skeleton
                .bones
                .iter()
                .filter(|b| own.bones.iter().any(|o| o.hash == b.hash))
                .count();
            if fits * 2 < skeleton.bones.len()
                || best.as_ref().is_some_and(|b| b.0 >= bank.clips.len())
            {
                continue;
            }
            let sets = bank
                .clips
                .iter()
                .map(|c| bone_set(rigs, c.bone_set).map(<[usize]>::to_vec))
                .collect();
            let clips = bank.clips.len();
            let skeleton = own.clone();
            best = Some((
                clips,
                Self {
                    data,
                    bank,
                    skeleton,
                    sets,
                },
            ));
        }
        best.map(|b| b.1).ok_or_else(none)
    }

    pub fn names(&self) -> Vec<String> {
        self.bank.clips.iter().map(|c| c.display_name()).collect()
    }

    /// The tracks of a clip.
    pub fn tracks(&self, clip: usize) -> Result<Vec<BoneTrack>> {
        let none = || Error::InvalidArgument("the clip has no bones".into());
        let set = self.sets.get(clip).and_then(Option::as_ref);
        self.bank.clips[clip].decode(&self.data, set.ok_or_else(none)?)
    }

    /// The skeleton the clips are for.
    pub fn skeleton(&self) -> &Skeleton {
        &self.skeleton
    }
}

/// Bone → model space at `frame`: the bind pose where nothing moves.
pub fn globals(skeleton: &Skeleton, tracks: &[BoneTrack], frame: usize) -> Vec<Mat4> {
    let mut locals = skeleton.bind_locals();
    for t in tracks {
        if let (Some(l), Some(q), Some(p)) = (
            locals.get_mut(t.bone),
            t.rotations.get(frame).or(t.rotations.last()),
            t.translations.get(frame).or(t.translations.last()),
        ) {
            *l = math::compose(*p, *q, [1.0; 3]);
        }
    }
    let mut out: Vec<Mat4> = Vec::with_capacity(locals.len());
    for (i, bone) in skeleton.bones.iter().enumerate() {
        out.push(match bone.parent.filter(|&p| p < i) {
            Some(p) => math::multiply(&out[p], &locals[i]),
            None => locals[i],
        });
    }
    out
}

/// What moves the vertices of a model bound to `model`: a matrix per bone of
/// it, from the bones of `skeleton` in `globals` by name.
pub fn matrices(model: &Skeleton, skeleton: &Skeleton, globals: &[Mat4]) -> Vec<Mat4> {
    model
        .bones
        .iter()
        .map(|b| {
            skeleton
                .bones
                .iter()
                .position(|x| x.hash == b.hash)
                .map_or(math::IDENTITY, |i| {
                    math::multiply(&globals[i], &b.inverse_bind)
                })
        })
        .collect()
}
