//! The movie of an `apx` file: the `apti`, `cons` and `rubi` blocks, as far
//! as the toolkit edits them — clips, their frames, the labels of the frames,
//! and pictures shown by a frame.
//!
//! # Layout
//!
//! Numbers are little-endian, pointers are offsets in the `apti` block.
//!
//! ```text
//! cons  0x14  u32  offset of the movie character
//! character   u32 kind, u32 0x09876543, then by kind:
//!   1 shape   f32[4] bounds (left, top, right, bottom), u32 geometry id
//!   5 clip    u32 frame count, u32 pointer to the frames, u32
//!   9 movie   as a clip, then u32 character count, u32 pointer to their
//!             pointers (character 0 is the movie itself), u32 width, height, …
//! frame       u32 count, u32 pointer to the array of pointers to its items
//! item        u32 kind, then by kind:
//!   1 action  u32 pointer to the code
//!   2 label   u32 pointer to the name (NUL-terminated), u32 flags, u32 frame
//!   3 place   u32 flags, u32 depth, u32 character, f32[6] matrix, 3 words,
//!             0x34: u32 pointer to a name, u32, u32 pointer to its actions
//!   4 remove  u32 depth
//! rubi        records: u32 geometry id (that of the character), u32 size of
//!             the record, then meshes: u32 size, f32[4] colour, two rows of
//!             f32[4] from a point to u and v, u32 texture (from 1, 0: none),
//!             u32 0, u32 corners, f32[2] each
//! ```
//!
//! This was read from the 97 files of the game (exe 1.0.789.0) and agrees
//! with what is known of Apt in other games of EA; every character, frame and
//! geometry record of the 97 reads this way. Pointers inside the code of
//! actions are not read, so the movie is never rebuilt: what is new goes to
//! its end, and only the records that count and point at it change in place.
//! That also keeps the edits of several mods apart ([`super::delta::apx`]).

use std::collections::HashSet;

use super::apx::{APT_SIGNATURE, AptFile, Block, CONSTANTS_SIGNATURE};
use super::apx::{TAG_APT, TAG_CONSTANTS, TAG_TEXTURE_DATA, TAG_TEXTURE_HEADER};
use super::tg4::{self, Format, PARAM_DATA_SIZE, PARAM_FORMAT, ParamValue};
use crate::hash::crc32;
use crate::{Error, Result};

/// The block with the geometry of the shapes.
pub const TAG_GEOMETRY: [u8; 4] = *b"rubi";

const SIGNATURE: u32 = 0x0987_6543;
const SHAPE: u32 = 1;
const CLIP: u32 = 5;
const MOVIE: u32 = 9;
const ACTION: u32 = 1;
const LABEL: u32 = 2;
const PLACE: u32 = 3;
/// Size of a place item.
const PLACE_SIZE: usize = 0x40;
/// Flags of a place item that shows another character at a depth in use.
const REPLACE: u32 = 3;
/// Flags of the label items of the game.
const LABEL_FLAGS: u32 = 0x70000;
/// The code `stop()`.
const STOP: [u8; 2] = [7, 0];

fn bad(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// A label of a frame of a clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// Number of the clip among the characters of the movie.
    pub clip: usize,
    pub frame: usize,
    /// Which of the items of the frame it is.
    pub item: usize,
    /// Offset of the name in the movie.
    pub name_at: usize,
    pub name: String,
}

/// The bounds of a shape: left, top, right, bottom.
pub type Bounds = [f32; 4];

/// The pixels of an embedded texture: one level, no mip levels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u16,
    pub height: u16,
    pub format: Format,
    pub data: Vec<u8>,
}

impl Picture {
    /// RGBA pixels as every texture of the interface files holds them.
    pub fn from_rgba(width: u16, height: u16, rgba: &[u8]) -> Result<Self> {
        let format = Format::Dxt5;
        let data = super::pixels::encode(&format, width.into(), height.into(), rgba)?;
        Ok(Self {
            width,
            height,
            format,
            data,
        })
    }

    fn check(&self) -> Result<()> {
        let size = (self.format).surface_size(self.width.into(), self.height.into());
        match self.width.is_power_of_two()
            && self.height.is_power_of_two()
            && size == Some(self.data.len())
        {
            true => Ok(()),
            false => Err(bad(format!(
                "a picture of {}×{} {} with {} bytes is not a texture of the interface",
                self.width,
                self.height,
                self.format.name(),
                self.data.len()
            ))),
        }
    }
}

struct Movie {
    data: Vec<u8>,
    root: usize,
}

struct Clip {
    character: usize,
    at: usize,
    frames: usize,
    frames_at: usize,
}

impl Movie {
    fn of(file: &AptFile) -> Result<Self> {
        let block = |tag, signature: &[u8], what| {
            file.block(tag)
                .map(|b| &b.data)
                .filter(|d| d.starts_with(signature))
                .ok_or_else(|| Error::malformed("apx", 0, format!("no {what}")))
        };
        let constants = block(TAG_CONSTANTS, CONSTANTS_SIGNATURE, "constants")?;
        let data = block(TAG_APT, APT_SIGNATURE, "movie")?.clone();
        let root = word(constants, 0x14)
            .map(|at| at as usize)
            .filter(|&at| word(&data, at) == Some(MOVIE) && word(&data, at + 4) == Some(SIGNATURE))
            .ok_or_else(|| Error::malformed("apx", 0x14, "the movie character is not there"))?;
        Ok(Self { data, root })
    }

    fn word(&self, at: usize) -> Result<u32> {
        word(&self.data, at)
            .ok_or_else(|| Error::malformed("apx movie", at, "a pointer leads out of the movie"))
    }

    fn at(&self, at: usize) -> Result<usize> {
        Ok(self.word(at)? as usize)
    }

    /// The words at the pointer `at`, `count` of them.
    fn words(&self, at: usize, count: usize) -> Result<Vec<u32>> {
        if count > self.data.len() / 4 {
            return Err(Error::malformed("apx movie", at, "a count is too large"));
        }
        (0..count).map(|k| self.word(at + 4 * k)).collect()
    }

    fn characters(&self) -> Result<Vec<u32>> {
        self.words(self.at(self.root + 0x18)?, self.at(self.root + 0x14)?)
    }

    fn clips(&self) -> Result<Vec<Clip>> {
        let mut out = Vec::new();
        for (character, at) in self.characters()?.into_iter().enumerate() {
            let at = at as usize;
            if at != 0 && self.word(at)? == CLIP {
                out.push(Clip {
                    character,
                    at,
                    frames: self.at(at + 8)?,
                    frames_at: self.at(at + 12)?,
                });
            }
        }
        Ok(out)
    }

    /// The items of the frame whose record is at `record`.
    fn items(&self, record: usize) -> Result<Vec<u32>> {
        match self.at(record)? {
            0 => Ok(Vec::new()),
            count => self.words(self.at(record + 4)?, count),
        }
    }

    fn name(&self, at: usize) -> Result<&[u8]> {
        let rest = self.data.get(at..).unwrap_or_default();
        let len = rest.iter().position(|&b| b == 0);
        len.map(|len| &rest[..len])
            .ok_or_else(|| Error::malformed("apx movie", at, "a name does not end"))
    }

    fn labels(&self) -> Result<Vec<Label>> {
        let mut out = Vec::new();
        for clip in self.clips()? {
            for frame in 0..clip.frames {
                for (item, at) in self
                    .items(clip.frames_at + 8 * frame)?
                    .into_iter()
                    .enumerate()
                {
                    let at = at as usize;
                    if self.word(at)? != LABEL {
                        continue;
                    }
                    let name_at = self.at(at + 4)?;
                    out.push(Label {
                        clip: clip.character,
                        frame,
                        item,
                        name_at,
                        name: String::from_utf8_lossy(self.name(name_at)?).into_owned(),
                    });
                }
            }
        }
        Ok(out)
    }

    fn record(&self, label: &Label) -> Result<usize> {
        self.clips()?
            .iter()
            .find(|c| c.character == label.clip)
            .map(|c| c.frames_at + 8 * label.frame)
            .ok_or_else(|| bad("the clip of a label is gone"))
    }

    // ---- writing ----

    fn put(&mut self, at: usize, value: u32) {
        self.data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Appends `words` on a word boundary; returns where they are.
    fn push_words(&mut self, words: &[u32]) -> Result<u32> {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let at = self.data.len();
        for word in words {
            self.data.extend_from_slice(&word.to_le_bytes());
        }
        offset(at)
    }

    fn push_name(&mut self, name: &str) -> Result<u32> {
        let at = self.push_words(&[])?;
        self.data.extend_from_slice(name.as_bytes());
        self.data.push(0);
        Ok(at)
    }

    fn set_items(&mut self, record: usize, items: &[u32]) -> Result<()> {
        let at = self.push_words(items)?;
        self.put(record, offset(items.len())?);
        self.put(record + 4, at);
        Ok(())
    }

    /// Puts the movie back. Its length keeps the remainder by 16 it had, so
    /// the blocks after it stay aligned as they were, with the same `alig`
    /// blocks.
    fn store(mut self, file: &mut AptFile) -> Result<()> {
        let was = file.block(TAG_APT).map_or(0, |b| b.data.len());
        let grown = self.data.len().saturating_sub(was);
        self.data.resize(was + grown.next_multiple_of(16), 0);
        file.set_apt(self.data)
    }
}

fn word(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn offset(at: usize) -> Result<u32> {
    u32::try_from(at).map_err(|_| bad("the interface movie is larger than 4 GB"))
}

/// What can be the name of a label: what the scripts of the interface can
/// write and a list of the labels can show.
fn check_name(name: &str) -> Result<()> {
    match !name.is_empty() && name.len() <= 255 && name.bytes().all(|b| b.is_ascii_graphic()) {
        true => Ok(()),
        false => Err(bad(format!(
            "`{}` is not a name of a frame",
            name.escape_debug()
        ))),
    }
}

impl AptFile {
    /// The labels of the frames of all clips, in the order of the clips.
    pub fn frame_labels(&self) -> Result<Vec<Label>> {
        Movie::of(self)?.labels()
    }

    /// Gives every frame labelled `beside` the label `name` as well. Returns
    /// the number of these frames; with none nothing changes.
    pub fn add_label(&mut self, beside: &str, name: &str) -> Result<usize> {
        check_name(name)?;
        let mut movie = Movie::of(self)?;
        let mut frames = movie.labels()?;
        frames.retain(|l| l.name == beside);
        frames.dedup_by_key(|l| (l.clip, l.frame));
        if frames.is_empty() {
            return Ok(0);
        }
        let name = movie.push_name(name)?;
        for label in &frames {
            let record = movie.record(label)?;
            let mut items = movie.items(record)?;
            let item = movie.push_words(&[LABEL, name, LABEL_FLAGS, offset(label.frame)?])?;
            items.insert(label.item + 1, item);
            movie.set_items(record, &items)?;
        }
        movie.store(self)?;
        Ok(frames.len())
    }

    /// Takes the labels `names` off their frames. Returns how many went.
    pub fn remove_labels(&mut self, names: &[String]) -> Result<usize> {
        let mut movie = Movie::of(self)?;
        let mut labels = movie.labels()?;
        labels.retain(|l| names.contains(&l.name));
        // From the last item of a frame to the first, so that the places of
        // the others hold.
        for label in labels.iter().rev() {
            let record = movie.record(label)?;
            let mut items = movie.items(record)?;
            items.remove(label.item);
            let at = movie.at(record + 4)?;
            for (k, &item) in items.iter().enumerate() {
                movie.put(at + 4 * k, item);
            }
            movie.put(record, offset(items.len())?);
        }
        movie.store(self)?;
        Ok(labels.len())
    }

    /// The clips that show pictures by the label of a frame and have the
    /// label `beside`: the number of each and the place its picture takes in
    /// it. A clip whose last frame does not show one shape alone is left out:
    /// a new frame is made after the last one.
    pub fn picture_clips(&self, beside: &str) -> Result<Vec<(usize, Bounds)>> {
        let movie = Movie::of(self)?;
        let with: HashSet<usize> = movie
            .labels()?
            .into_iter()
            .filter(|l| l.name == beside)
            .map(|l| l.clip)
            .collect();
        let mut out = Vec::new();
        for clip in movie.clips()? {
            if with.contains(&clip.character)
                && let Some((_, bounds)) = last_picture(&movie, &clip)?
            {
                out.push((clip.character, bounds));
            }
        }
        Ok(out)
    }

    /// Adds a picture to every clip of [`Self::picture_clips`]: a frame at
    /// its end with the labels `names` that shows `picture`. The picture is
    /// spread over the places of all these clips together, so a clip shows
    /// the part of it that lies in its own place. Returns the number of the
    /// clips; with none nothing changes.
    pub fn add_picture(
        &mut self,
        beside: &str,
        names: &[String],
        picture: &Picture,
    ) -> Result<usize> {
        picture.check()?;
        for name in names {
            check_name(name)?;
        }
        let clips = self.picture_clips(beside)?;
        let Some(canvas) = clips.iter().map(|c| c.1).reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        }) else {
            return Ok(0);
        };
        if names.is_empty() {
            return Err(bad("a picture needs a label"));
        }
        let mut geometry = self
            .block(TAG_GEOMETRY)
            .ok_or_else(|| bad("the interface file has no geometry"))?
            .data
            .clone();
        let number = self.push_texture(picture)?;
        let mut movie = Movie::of(self)?;
        let mut name_offsets = Vec::new();
        for name in names {
            name_offsets.push(movie.push_name(name)?);
        }
        for &(clip, bounds) in &clips {
            // The shape.
            let mut characters = movie.characters()?;
            let id = offset(characters.len())?;
            let [left, top, right, bottom] = bounds.map(f32::to_bits);
            characters.push(movie.push_words(&[SHAPE, SIGNATURE, left, top, right, bottom, id])?);
            let at = movie.push_words(&characters)?;
            let root = movie.root;
            movie.put(root + 0x14, id + 1);
            movie.put(root + 0x18, at);
            geometry.extend_from_slice(&quad(id, number, bounds, canvas));
            // The frame, made after the last one.
            let clip = movie
                .clips()?
                .into_iter()
                .find(|c| c.character == clip)
                .ok_or_else(|| bad("a clip is gone"))?;
            let (place, _) = last_picture(&movie, &clip)?.ok_or_else(|| bad("a clip is gone"))?;
            let mut items = Vec::new();
            let code = movie.push_words(&[u32::from(STOP[0])])?;
            items.push(movie.push_words(&[ACTION, code])?);
            for &name in &name_offsets {
                items.push(movie.push_words(&[LABEL, name, LABEL_FLAGS, offset(clip.frames)?])?);
            }
            let mut words = movie.words(place, PLACE_SIZE / 4)?;
            words[3] = id;
            items.push(movie.push_words(&words)?);
            let items_at = movie.push_words(&items)?;
            let mut frames = movie.words(clip.frames_at, 2 * clip.frames)?;
            frames.extend([offset(items.len())?, items_at]);
            let at = movie.push_words(&frames)?;
            movie.put(clip.at + 8, offset(clip.frames + 1)?);
            movie.put(clip.at + 12, at);
        }
        movie.store(self)?;
        self.set_block(TAG_GEOMETRY, geometry)?;
        Ok(clips.len())
    }

    /// The number (from 0) of the embedded texture the first shape of the
    /// frame labelled `name` shows.
    pub fn picture_texture(&self, name: &str) -> Result<Option<usize>> {
        let movie = Movie::of(self)?;
        let Some(label) = movie.labels()?.into_iter().find(|l| l.name == name) else {
            return Ok(None);
        };
        let characters = movie.characters()?;
        for item in movie.items(movie.record(&label)?)? {
            let item = item as usize;
            if movie.word(item)? != PLACE {
                continue;
            }
            let id = movie.word(item + 12)?;
            let is_shape = match characters.get(id as usize) {
                Some(&at) if at != 0 => movie.word(at as usize)? == SHAPE,
                _ => false,
            };
            let texture = is_shape
                .then(|| self.geometry(id))
                .flatten()
                .and_then(|g| word(g, 0x3C));
            return Ok(texture.and_then(|t| t.checked_sub(1)).map(|t| t as usize));
        }
        Ok(None)
    }

    /// The geometry record `id`.
    fn geometry(&self, id: u32) -> Option<&[u8]> {
        let mut rest = &self.block(TAG_GEOMETRY)?.data[..];
        while let (Some(this), Some(size)) = (word(rest, 0), word(rest, 4)) {
            let size = (size as usize).max(8);
            if this == id {
                return rest.get(..size);
            }
            rest = rest.get(size..)?;
        }
        None
    }

    /// Adds an embedded texture after the others; returns its number, from 1.
    /// The textures are named by their numbers, and so is this one.
    fn push_texture(&mut self, picture: &Picture) -> Result<u32> {
        let header_block = self
            .blocks
            .iter()
            .rposition(|b| b.tag == TAG_TEXTURE_HEADER)
            .ok_or_else(|| bad("the interface file has no textures to add one to"))?;
        let last = self
            .blocks
            .iter()
            .rposition(|b| b.tag == TAG_TEXTURE_DATA)
            .filter(|&at| at > header_block)
            .ok_or_else(|| bad("the interface file has no textures to add one to"))?;
        let number = offset(self.texture_slots()?.len() + 1)?;
        let mut set = tg4::parse_set(&self.blocks[header_block].data)?;
        let mut header = set
            .first()
            .ok_or_else(|| bad("the interface file has no textures to add one to"))?
            .clone();
        header.name = number.to_string();
        header.name_hash = crc32(format!("{}{number}", header.package).as_bytes());
        header.data_size = offset(picture.data.len())?;
        (header.width, header.height) = (picture.width, picture.height);
        header.surface_count = 1;
        let format = picture.format.name().to_owned();
        header.set_param(PARAM_FORMAT, ParamValue::Str(format));
        if header.param(PARAM_DATA_SIZE).is_some() {
            header.set_param(PARAM_DATA_SIZE, ParamValue::Int(header.data_size));
        }
        set.push(header);
        self.blocks[header_block].data = tg4::set_to_bytes(&set)?;
        self.blocks.insert(
            last + 1,
            Block {
                tag: TAG_TEXTURE_DATA,
                data: picture.data.clone(),
            },
        );
        self.align_blocks();
        Ok(number)
    }
}

/// The place item and the bounds of the one shape the last frame of `clip`
/// puts at the depth of the one before it.
fn last_picture(movie: &Movie, clip: &Clip) -> Result<Option<(usize, Bounds)>> {
    let Some(last) = clip.frames.checked_sub(1) else {
        return Ok(None);
    };
    let mut found = None;
    for item in movie.items(clip.frames_at + 8 * last)? {
        let item = item as usize;
        match movie.word(item)? {
            LABEL => {}
            ACTION => {
                let code = movie.at(item + 4)?;
                if movie.data.get(code..code.saturating_add(2)) != Some(&STOP[..]) {
                    return Ok(None);
                }
            }
            PLACE if found.is_none() && movie.word(item + 4)? == REPLACE => {
                let id = movie.at(item + 12)?;
                let at = movie.characters()?.get(id).copied().unwrap_or(0) as usize;
                if at == 0 || movie.word(at)? != SHAPE {
                    return Ok(None);
                }
                // A name or code of its own would be shared with the copy.
                if movie.word(item + 0x34)? != 0 || movie.word(item + 0x3C)? != 0 {
                    return Ok(None);
                }
                let b = movie.words(at + 8, 4)?;
                found = Some((item, [b[0], b[1], b[2], b[3]].map(f32::from_bits)));
            }
            _ => return Ok(None),
        }
    }
    Ok(found)
}

/// A geometry record: the rectangle `bounds` with the part of texture
/// `number` that lies over it when the texture covers `canvas`.
fn quad(id: u32, number: u32, bounds: Bounds, canvas: Bounds) -> Vec<u8> {
    let [left, top, right, bottom] = bounds;
    let (w, h) = (canvas[2] - canvas[0], canvas[3] - canvas[1]);
    let mut out = Vec::new();
    let mut words = |words: &[u32]| {
        for word in words {
            out.extend_from_slice(&word.to_le_bytes());
        }
    };
    let floats = [
        [0.5, 0.5, 0.5, 1.0],
        [1.0 / w, 0.0, -canvas[0] / w, 1.0],
        [0.0, 1.0 / h, -canvas[1] / h, 1.0],
    ];
    words(&[id, 0x68, 0x60]);
    words(
        &floats
            .concat()
            .into_iter()
            .map(f32::to_bits)
            .collect::<Vec<_>>(),
    );
    words(&[number, 0, 4]);
    words(&[right, bottom, left, bottom, right, top, left, top].map(f32::to_bits));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{PORTRAIT, portraits};

    fn picture(value: u8) -> Picture {
        Picture::from_rgba(16, 8, &[value; 16 * 8 * 4]).unwrap()
    }

    fn halves() -> AptFile {
        portraits("hud", &[[20.0, 0.0, 40.0, 40.0], [0.0, 0.0, 20.0, 40.0]]).unwrap()
    }

    #[test]
    fn a_label_goes_beside_another_in_every_clip() {
        let mut file = halves();
        let before = file.clone();
        assert_eq!(file.add_label("p9", "p10").unwrap(), 0);
        assert_eq!(file, before);
        assert_eq!(file.add_label(PORTRAIT, "p10").unwrap(), 2);
        assert_eq!(file.add_label(PORTRAIT, "p11").unwrap(), 2);
        let names = |file: &AptFile| -> Vec<(usize, usize, String)> {
            let labels = file.frame_labels().unwrap().into_iter();
            labels.map(|l| (l.clip, l.frame, l.name)).collect()
        };
        let expect = |list: &[&str]| -> Vec<(usize, usize, String)> {
            let of = |clip| list.iter().map(move |n| (clip, 1, (*n).to_owned()));
            of(2).chain(of(4)).collect()
        };
        assert_eq!(names(&file), expect(&["p1", "p11", "p10"]));
        // Everything of the movie but the records of the frames stays.
        let movie = |f: &AptFile| f.block(TAG_APT).unwrap().data.clone();
        let (old, new) = (movie(&before), movie(&file));
        let changed = (0..old.len()).filter(|&i| old[i] != new[i]).count();
        assert!(changed <= 16, "{changed}");
        assert_eq!(new.len() % 16, old.len() % 16);
        assert_eq!(file.blocks.len(), before.blocks.len());
        assert_eq!(file.remove_labels(&["p10".into()]).unwrap(), 2);
        assert_eq!(names(&file), expect(&["p1", "p11"]));
        assert!(file.add_label(PORTRAIT, "").is_err());
        assert!(file.add_label(PORTRAIT, "a\0b").is_err());
    }

    #[test]
    fn a_picture_is_a_new_frame_and_each_clip_shows_its_part() {
        let mut file = halves();
        let names = ["p10".to_owned(), "p-3".to_owned()];
        assert_eq!(file.add_picture("p9", &names, &picture(1)).unwrap(), 0);
        assert_eq!(file.add_picture(PORTRAIT, &names, &picture(9)).unwrap(), 2);
        let bytes = file.to_bytes().unwrap();
        let file = AptFile::parse(&bytes).unwrap();
        let labels = file.frame_labels().unwrap();
        for clip in [2, 4] {
            let of: Vec<_> = labels.iter().filter(|l| l.clip == clip).collect();
            assert_eq!(of.len(), 3);
            assert_eq!((of[1].frame, of[2].frame), (2, 2));
            assert_eq!((of[1].name.as_str(), of[2].name.as_str()), ("p10", "p-3"));
        }
        let textures = file.textures().unwrap();
        assert_eq!(textures.len(), 3);
        let t = &textures[2];
        assert_eq!((t.header.name.as_str(), t.header.width), ("3", 16));
        assert_eq!(t.header.name_hash, crc32(b"ui_hud3"));
        assert_eq!(file.picture_texture("p10").unwrap(), Some(2));
        assert_eq!(file.picture_texture(PORTRAIT).unwrap(), Some(0));
        // The two halves of the picture: u of the corners of each.
        let u = |id: u32| {
            let g = file.geometry(id).unwrap();
            let f = |at: usize| f32::from_bits(word(g, at).unwrap());
            [0x48, 0x50].map(|corner| f(corner) * f(0x1C) + f(0x24))
        };
        assert_eq!(u(5), [1.0, 0.5]);
        assert_eq!(u(6), [0.5, 0.0]);
        // A second one goes after the first, in clips that have either.
        let mut file = file;
        let more = ["p20".to_owned()];
        assert_eq!(file.add_picture("p10", &more, &picture(3)).unwrap(), 2);
        let last = file.frame_labels().unwrap().pop().unwrap();
        assert_eq!((last.frame, last.name.as_str()), (3, "p20"));
        let mut odd = picture(1);
        odd.data.pop();
        assert!(file.add_picture(PORTRAIT, &more, &odd).is_err());
    }

    #[test]
    fn a_damaged_movie_is_an_error() {
        let file = halves();
        let movie = file.block(TAG_APT).unwrap().data.clone();
        for at in (12..movie.len()).step_by(4) {
            for value in [0u32, 5, 0x7FFF_FFFC, u32::MAX] {
                let mut data = movie.clone();
                let end = (at + 4).min(data.len());
                data[at..end].copy_from_slice(&value.to_le_bytes()[..end - at]);
                let mut file = file.clone();
                file.set_apt(data).unwrap();
                let _ = file.add_label(PORTRAIT, "p10");
                let _ = file.add_picture(PORTRAIT, &["p11".into()], &picture(1));
                let _ = file.picture_texture(PORTRAIT);
            }
        }
        for constants in [
            &b"Apt constant file\x1a\0"[..],
            b"Apt constant file\x1a\0\0\xff\xff\xff\xff",
        ] {
            let mut file = file.clone();
            file.set_constants(constants.to_vec()).unwrap();
            assert!(file.frame_labels().is_err());
        }
    }
}
