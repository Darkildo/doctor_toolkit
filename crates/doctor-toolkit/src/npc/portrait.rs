//! The portrait of a made man: a frame of a clip in the interface files.
//!
//! The family tree, the notice about a hire and the crew panel draw a made
//! man as a frame of the clips `pf_portraits` (`shared.apx`) and two of
//! `hud.apx`: one frame a recruit, with the label `p` and the hash of his
//! name's text (`NPC.18`) as a decimal number. A new man has a new hash and
//! so no frame, and the game shows the default head. He gets either the
//! frame of the recruit he is made after ([`share`]) or a frame of his own
//! ([`own`]). What is written into the files: [`crate::resource::apt`].

use std::path::Path;

use super::{Portrait, bad};
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::sdbm;
use crate::resource::apt::Picture;
use crate::resource::apx::AptFile;
use crate::resource::{picture, pixels};
use crate::workspace::Workspace;
use crate::{Error, Result};

const TYPE_APX: u32 = sdbm(b"apx");
/// Sides of the pictures in the files: the smallest and the largest.
const SIDES: (usize, usize) = (64, 512);

/// Changes every interface file of the game `change` has something for; it
/// returns the number of clips it changed.
fn in_files(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    id: &str,
    change: impl Fn(&mut AptFile) -> Result<usize>,
) -> Result<usize> {
    let mut clips = 0;
    for e in &index.entries {
        if e.header.type_id != TYPE_APX {
            continue;
        }
        let (stream, resource) = (e.stream as usize, e.resource as usize);
        let mut apx = AptFile::parse(&ws.current_data(game, stream, resource)?)?;
        // A file without a movie the toolkit reads has no portraits.
        if apx.frame_labels().is_err() {
            continue;
        }
        let count = change(&mut apx)?;
        if count == 0 {
            continue;
        }
        ws.set_resource(
            game,
            stream,
            resource,
            apx.to_bytes()?,
            &format!("Portrait of character {id}"),
        )?;
        clips += count;
    }
    Ok(clips)
}

/// Gives the man whose name's text has the hash `new` the frames of the one
/// with `base` in every interface file of the game. Returns how many clips
/// got it: 0 when the game has no portrait of the base.
pub(super) fn share(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    base: u32,
    new: u32,
    id: &str,
) -> Result<usize> {
    in_files(game, index, ws, id, |apx| {
        let mut frames = 0;
        for name in labels(new) {
            frames = apx.add_label(&labels(base)[0], &name)?;
        }
        Ok(frames)
    })
}

/// Gives him frames with a picture of his own in the clips that have one of
/// `base`. Returns how many clips got it.
pub(super) fn own(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    (base, new): (u32, u32),
    portrait: &Portrait,
    id: &str,
) -> Result<usize> {
    let (face, icon) = portrait.read()?;
    let beside = &labels(base)[0];
    in_files(game, index, ws, id, |apx| {
        let clips = apx.picture_clips(beside)?;
        let Some(place) = clips.iter().map(|c| c.1).reduce(union) else {
            return Ok(0);
        };
        let size = [place[2] - place[0], place[3] - place[1]];
        // The square clips are the small pictures of the crew panel, which
        // lie on a black disc.
        let picture = match size[0] >= size[1] {
            true => icon.as_ref().unwrap_or(&face).fitted(size, Shape::Disc)?,
            false => face.fitted(size, Shape::Whole)?,
        };
        apx.add_picture(beside, &labels(new), &picture)
    })
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// The labels of a hash: the scripts of the interface write `"p" + id`.
/// Every hash of the game's recruits is below 2^31, so how a larger one is
/// written — with a sign or without — is not to be seen there: both ways.
fn labels(hash: u32) -> Vec<String> {
    let mut out = vec![format!("p{hash}")];
    if let Ok(signed) = i32::try_from(i64::from(hash) - (1 << 32)) {
        out.push(format!("p{signed}"));
    }
    out
}

/// A picture of a file, as RGBA pixels.
struct Pixels {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

/// What of a picture is seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Whole,
    /// The disc in the middle: the rest is transparent.
    Disc,
}

impl Portrait {
    fn read(&self) -> Result<(Pixels, Option<Pixels>)> {
        let icon = self.icon.as_deref().map(Pixels::read).transpose()?;
        Ok((Pixels::read(&self.image)?, icon))
    }

    /// Whether the pictures can be read: what [`super::create()`] refuses,
    /// before anything is made.
    pub fn check(&self) -> Result<()> {
        self.read().map(|_| ())
    }
}

impl Pixels {
    fn read(path: &Path) -> Result<Self> {
        let file = std::fs::read(path).map_err(|e| Error::io(path, e))?;
        let (width, height, rgba) =
            picture::decode(&file).map_err(|e| bad(format!("{}: {e}", path.display())))?;
        if width == 0 || height == 0 {
            return Err(bad(format!("{}: the picture is empty", path.display())));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// The part of the picture with the proportions of a place of the size
    /// `place`, in the pixels of a texture: from the middle, and from above
    /// the middle when the top and the bottom are cut, where the face is.
    fn fitted(&self, place: [f32; 2], shape: Shape) -> Result<Picture> {
        let (width, height) = (self.width as f32, self.height as f32);
        let scale = (width / place[0]).min(height / place[1]);
        let side = |of: f32, whole: usize| ((of * scale).round() as usize).clamp(1, whole);
        let (w, h) = (side(place[0], self.width), side(place[1], self.height));
        let (left, top) = ((self.width - w) / 2, (self.height - h) / 3);
        let mut cut = Vec::with_capacity(w * h * 4);
        for y in top..top + h {
            let at = (y * self.width + left) * 4;
            cut.extend_from_slice(&self.rgba[at..at + w * 4]);
        }
        let texture = |of: f32| {
            (of.ceil() as usize)
                .next_power_of_two()
                .clamp(SIDES.0, SIDES.1)
        };
        let (tw, th) = (texture(place[0]), texture(place[1]));
        let mut rgba = pixels::resize(w, h, &cut, tw, th);
        if shape == Shape::Disc {
            let radius = tw.min(th) as f32 / 2.0;
            for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
                let x = (i % tw) as f32 + 0.5 - tw as f32 / 2.0;
                let y = (i / tw) as f32 + 0.5 - th as f32 / 2.0;
                // One pixel of the edge is half seen.
                let seen = (radius - x.hypot(y)).clamp(0.0, 1.0);
                pixel[3] = (f32::from(pixel[3]) * seen).round() as u8;
            }
        }
        Picture::from_rgba(tw as u16, th as u16, &rgba)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_above_two_to_the_31_has_two_labels() {
        assert_eq!(labels(7), ["p7"]);
        assert_eq!(labels(4000000001), ["p4000000001", "p-294967295"]);
    }

    #[test]
    fn a_picture_is_cut_to_the_proportions_of_the_place() {
        // Rows of one colour each: 0, 1, 2 …
        let (width, height) = (100usize, 200usize);
        let rgba = (0..height)
            .flat_map(|y| [y as u8, 0, 0, 255].repeat(width))
            .collect();
        let source = Pixels {
            width,
            height,
            rgba,
        };
        let square = source.fitted([40.0, 40.0], Shape::Whole).unwrap();
        assert_eq!((square.width, square.height), (64, 64));
        let rgba = pixels::decode(&square.format, 64, 64, &square.data).unwrap();
        // From a third of the hundred rows that go.
        assert!((30..=38).contains(&rgba[0]), "{}", rgba[0]);
        assert!((126..=136).contains(&rgba[rgba.len() - 4]));
        let tall = source.fitted([256.0, 332.0], Shape::Whole).unwrap();
        assert_eq!((tall.width, tall.height), (256, 512));
        let disc = source.fitted([40.0, 40.0], Shape::Disc).unwrap();
        let rgba = pixels::decode(&disc.format, 64, 64, &disc.data).unwrap();
        let alpha = |x: usize, y: usize| rgba[(y * 64 + x) * 4 + 3];
        assert_eq!([alpha(0, 0), alpha(63, 63)], [0, 0]);
        assert_eq!([alpha(32, 32), alpha(32, 3)], [255, 255]);
    }
}
