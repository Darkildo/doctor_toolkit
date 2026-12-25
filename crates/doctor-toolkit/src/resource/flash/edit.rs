//! Changes to a movie. What is new goes to the end; see [the module](super).

use super::code::Script;
use super::ops::Pixels;
use super::*;
use crate::hash::crc32;
use crate::resource::apx::{TAG_TEXTURE_DATA, TAG_TEXTURE_HEADER};
use crate::resource::tg4::{
    self, Format, PARAM_DATA_SIZE, PARAM_FORMAT, Param, ParamValue, Tg4Header,
};

/// Flags of the label items of the game.
const LABEL_FLAGS: u32 = 0x70000;
/// Name of the texture parameter `clamp`.
const PARAM_WRAP: u32 = 0x7506_D366;
/// Colour of the triangles that show a picture in the files of the game.
const PICTURE_COLOUR: [f32; 4] = [0.5, 0.5, 0.5, 1.0];

/// Names a clip: `root`, a number, an exported name, or the names of
/// instances from the root with dots between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClipRef(pub String);

impl Default for ClipRef {
    fn default() -> Self {
        Self("root".into())
    }
}

impl std::fmt::Display for ClipRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for ClipRef {
    fn from(name: &str) -> Self {
        Self(name.into())
    }
}

impl From<u32> for ClipRef {
    fn from(id: u32) -> Self {
        Self(id.to_string())
    }
}

/// A character put in a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub name: String,
    pub matrix: Matrix,
    pub tint: u32,
    /// `None`: above all that is there.
    pub depth: Option<u32>,
}

impl Placed {
    pub fn at(name: &str, x: f32, y: f32) -> Self {
        Self {
            name: name.into(),
            matrix: [1.0, 0.0, 0.0, 1.0, x, y],
            tint: u32::MAX,
            depth: None,
        }
    }
}

/// A text field to add; see [`Text`].
pub type NewText = Text;

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// What scripts can call an instance by.
pub(super) fn check_name(name: &str) -> Result<()> {
    let ok = name.len() <= 63
        && (name.bytes().next()).is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    match ok {
        true => Ok(()),
        false => Err(invalid(format!(
            "`{}` cannot be a name: Latin letters, digits and _, not starting with a digit",
            name.escape_debug()
        ))),
    }
}

fn finite(values: &[f32]) -> Result<()> {
    match values.iter().all(|v| v.is_finite() && v.abs() < 1e6) {
        true => Ok(()),
        false => Err(invalid("a coordinate is not a sensible number")),
    }
}

impl Flash {
    /// The number of the clip `at` names.
    pub fn resolve(&self, at: &ClipRef) -> Result<u32> {
        let id = self.resolve_any(at)?;
        match self.characters()?.get(id as usize) {
            Some(Some(Character {
                kind: Kind::Clip { .. } | Kind::Movie { .. },
                ..
            })) => Ok(id),
            _ => Err(invalid(format!(
                "`{at}` in the movie `{}` is not a clip",
                self.title()
            ))),
        }
    }

    /// The number of the character `at` names, whatever it is.
    pub fn resolve_any(&self, at: &ClipRef) -> Result<u32> {
        let name = at.0.trim();
        if name.is_empty() || name == "root" || name == "_root" {
            return Ok(0);
        }
        let characters = self.characters()?;
        let missing = || {
            invalid(format!(
                "the movie `{}` has nothing called `{name}`",
                self.title()
            ))
        };
        if let Ok(id) = name.parse::<u32>() {
            return match characters.get(id as usize) {
                Some(Some(_)) => Ok(id),
                _ => Err(missing()),
            };
        }
        if let Some(e) = self.exports()?.iter().find(|e| e.name == name) {
            return Ok(e.character);
        }
        let mut id = 0;
        for part in name.trim_start_matches("root.").split('.') {
            let Some(Some(Character {
                kind: Kind::Clip { frames } | Kind::Movie { frames },
                ..
            })) = characters.get(id as usize)
            else {
                return Err(missing());
            };
            id = (frames.iter().flat_map(|f| &f.items))
                .find_map(|i| match &i.kind {
                    ItemKind::Place(p) if p.name == part => p.character,
                    _ => None,
                })
                .ok_or_else(missing)?;
        }
        Ok(id)
    }

    fn character_at(&self, id: u32) -> Result<usize> {
        match self.pointers()?.get(id as usize) {
            Some(&at) if at != 0 => Ok(at as usize),
            _ => Err(invalid(format!("there is no character {id} to change"))),
        }
    }

    /// Adds a character; returns its number.
    fn push_character(&mut self, words: &[u32]) -> Result<u32> {
        let at = self.data.push_words(words)?;
        self.push_pointer(at)
    }

    fn push_pointer(&mut self, at: u32) -> Result<u32> {
        let mut list = self.pointers()?;
        let id = list.len() as u32;
        list.push(at);
        let to = self.data.push_words(&list)?;
        self.data.put(self.root + 0x14, id + 1);
        self.data.put(self.root + 0x18, to);
        Ok(id)
    }

    /// Adds an empty clip; `export` is the name scripts attach it by.
    pub fn add_clip(&mut self, export: &str, frames: u32) -> Result<u32> {
        if !(1..=1000).contains(&frames) {
            return Err(invalid("a clip has from 1 to 1000 frames"));
        }
        let list = self.data.push_words(&vec![0; 2 * frames as usize])?;
        let id = self.push_character(&[CLIP, SIGNATURE, frames, list, 0])?;
        if !export.is_empty() {
            self.add_export(export, id)?;
        }
        Ok(id)
    }

    /// Gives a character a name scripts attach it by.
    pub fn add_export(&mut self, name: &str, character: u32) -> Result<()> {
        check_name(name)?;
        if self.exports()?.iter().any(|e| e.name == name) {
            return Err(invalid(format!(
                "the movie `{}` already exports `{name}`",
                self.title()
            )));
        }
        let (count, list) = (
            self.data.at(self.root + 0x30)?,
            self.data.at(self.root + 0x34)?,
        );
        let mut words = self.data.words(list, 2 * count)?;
        words.extend([self.data.push_text(name)?, character]);
        let to = self.data.push_words(&words)?;
        self.data.put(self.root + 0x30, count as u32 + 1);
        self.data.put(self.root + 0x34, to);
        Ok(())
    }

    /// The number a character of another movie has here; it is imported when
    /// it was not.
    pub fn import(&mut self, movie: &str, name: &str) -> Result<u32> {
        check_name(movie)?;
        if let Some(i) = (self.imports()?.iter()).find(|i| i.movie == movie && i.name == name) {
            return Ok(i.character);
        }
        let id = self.push_pointer(0)?;
        let (count, list) = (
            self.data.at(self.root + 0x28)?,
            self.data.at(self.root + 0x2C)?,
        );
        let mut words = self.data.words(list, 4 * count)?;
        words.extend([
            self.data.push_text(movie)?,
            self.data.push_text(name)?,
            id,
            0,
        ]);
        let to = self.data.push_words(&words)?;
        self.data.put(self.root + 0x28, count as u32 + 1);
        self.data.put(self.root + 0x2C, to);
        Ok(id)
    }

    /// The number of the font `name`, added when the movie does not use it.
    pub fn font(&mut self, name: &str) -> Result<u32> {
        for c in self.characters()?.into_iter().flatten() {
            if matches!(&c.kind, Kind::Font { name: n } if n == name) {
                return Ok(c.id);
            }
        }
        if name.is_empty() || !name.bytes().all(|b| (0x20..0x7F).contains(&b)) {
            return Err(invalid("a font has a Latin name"));
        }
        let name = self.data.push_text(name)?;
        self.push_character(&[FONT, SIGNATURE, name, 0, 0])
    }

    /// Adds a text field; [`Text::font`] is a character ([`Flash::font`]).
    pub fn add_text(&mut self, text: &NewText) -> Result<u32> {
        finite(&text.bounds)?;
        if !(1.0..=500.0).contains(&text.height) {
            return Err(invalid("the height of letters is from 1 to 500"));
        }
        if !text.variable.is_empty() {
            for part in text.variable.split('.') {
                check_name(part)?;
            }
        }
        let [l, t, r, b] = text.bounds.map(f32::to_bits);
        let (first, variable) = (
            self.data.push_text(&text.text)?,
            self.data.push_text(&text.variable)?,
        );
        self.push_character(&[
            TEXT,
            SIGNATURE,
            l,
            t,
            r,
            b,
            text.font,
            text.align,
            text.colour,
            text.height.to_bits(),
            u32::from(text.read_only),
            u32::from(text.multiline),
            u32::from(text.wrap),
            first,
            variable,
        ])
    }

    /// Changes a text field where it is.
    pub fn set_text(&mut self, id: u32, text: &Text) -> Result<()> {
        let at = self.character_at(id)?;
        let Kind::Text(old) = self.kind(at)? else {
            return Err(invalid(format!("character {id} is not a text field")));
        };
        finite(&text.bounds)?;
        for (k, value) in text.bounds.iter().enumerate() {
            self.data.put(at + 8 + 4 * k, value.to_bits());
        }
        let numbers = [
            text.font,
            text.align,
            text.colour,
            text.height.to_bits(),
            u32::from(text.read_only),
            u32::from(text.multiline),
            u32::from(text.wrap),
        ];
        for (k, value) in numbers.into_iter().enumerate() {
            self.data.put(at + 0x18 + 4 * k, value);
        }
        if text.text != old.text {
            let to = self.data.push_text(&text.text)?;
            self.data.put(at + 0x34, to);
        }
        if text.variable != old.variable {
            let to = self.data.push_text(&text.variable)?;
            self.data.put(at + 0x38, to);
        }
        Ok(())
    }

    /// Adds a shape of these triangles.
    pub fn add_shape(&mut self, bounds: Bounds, meshes: &[Mesh]) -> Result<u32> {
        finite(&bounds)?;
        let id = self.character_count()? as u32;
        let [l, t, r, b] = bounds.map(f32::to_bits);
        self.push_character(&[SHAPE, SIGNATURE, l, t, r, b, id])?;
        let mut out: Vec<u32> = vec![id, 0];
        for mesh in meshes {
            out.push(0x40 + 8 * mesh.corners.len() as u32);
            out.extend(mesh.colour.map(f32::to_bits));
            out.extend(mesh.uv.concat().into_iter().map(f32::to_bits));
            out.extend([mesh.texture.unwrap_or(0), 0, mesh.corners.len() as u32]);
            out.extend(mesh.corners.concat().into_iter().map(f32::to_bits));
        }
        out[1] = 4 * out.len() as u32;
        let bytes: Vec<u8> = out.iter().flat_map(|w| w.to_le_bytes()).collect();
        if let Some(block) = self.file.blocks.iter_mut().find(|b| b.tag == TAG_GEOMETRY) {
            block.data.extend_from_slice(&bytes);
        } else {
            let after = (self.file.blocks.iter()).position(|b| b.tag == TAG_CONSTANTS);
            self.file.blocks.insert(
                after.map_or(self.file.blocks.len(), |at| at + 1),
                Block {
                    tag: TAG_GEOMETRY,
                    data: bytes,
                },
            );
        }
        self.file.align_blocks();
        Ok(id)
    }

    /// Adds a rectangle of one colour, 0xAARRGGBB.
    pub fn add_box(&mut self, bounds: Bounds, colour: u32) -> Result<u32> {
        let [a, r, g, b] = colour.to_be_bytes().map(|v| f32::from(v) / 255.0);
        let mesh = Mesh {
            colour: [r, g, b, a],
            uv: [[0.0, 0.0, 0.0, 1.0]; 2],
            texture: None,
            corners: corners(bounds),
        };
        self.add_shape(bounds, &[mesh])
    }

    /// Adds a picture that fills `bounds`. Returns its character and the
    /// number of its texture.
    pub fn add_picture(&mut self, bounds: Bounds, pixels: &Pixels) -> Result<(u32, u32)> {
        let texture = self.push_texture(pixels)?;
        let [l, t, r, b] = bounds;
        let (w, h) = (r - l, b - t);
        if w <= 0.0 || h <= 0.0 {
            return Err(invalid("a picture needs a width and a height"));
        }
        let mesh = Mesh {
            colour: PICTURE_COLOUR,
            uv: [[1.0 / w, 0.0, -l / w, 1.0], [0.0, 1.0 / h, -t / h, 1.0]],
            texture: Some(texture),
            corners: corners(bounds),
        };
        Ok((self.add_shape(bounds, &[mesh])?, texture))
    }

    /// Adds an embedded texture; returns its number, from 1. Textures are
    /// named by their numbers.
    fn push_texture(&mut self, pixels: &Pixels) -> Result<u32> {
        let (width, height) = (pixels.width, pixels.height);
        if !width.is_power_of_two() || !height.is_power_of_two() || width.max(height) > 2048 {
            return Err(invalid(format!(
                "a picture of {width}×{height}: the sides must be powers of two up to 2048"
            )));
        }
        let data = pixels.data.clone();
        if Format::Dxt5.surface_size(width.into(), height.into()) != Some(data.len()) {
            return Err(invalid("the data of a picture are not DXT5 of its size"));
        }
        let number = self.file.texture_slots()?.len() as u32 + 1;
        let title = self.title();
        let last = |tag| self.file.blocks.iter().rposition(|b| b.tag == tag);
        let (header_block, mut set) = match last(TAG_TEXTURE_HEADER) {
            Some(at) => (Some(at), tg4::parse_set(&self.file.blocks[at].data)?),
            None => (None, Vec::new()),
        };
        let mut header = match set.first() {
            Some(first) => first.clone(),
            None => plain_header(&title),
        };
        header.name = number.to_string();
        header.name_hash = crc32(format!("{}{number}", header.package).as_bytes());
        header.data_size = data.len() as u32;
        (header.width, header.height) = (width, height);
        header.surface_count = 1;
        header.set_param(PARAM_FORMAT, ParamValue::Str(Format::Dxt5.name().into()));
        if header.param(PARAM_DATA_SIZE).is_some() {
            header.set_param(PARAM_DATA_SIZE, ParamValue::Int(header.data_size));
        }
        set.push(header);
        let headers = tg4::set_to_bytes(&set)?;
        let blocks = &mut self.file.blocks;
        match header_block {
            Some(at) => blocks[at].data = headers,
            None => blocks.push(Block {
                tag: TAG_TEXTURE_HEADER,
                data: headers,
            }),
        }
        let after = (blocks.iter())
            .rposition(|b| b.tag == TAG_TEXTURE_DATA || b.tag == TAG_TEXTURE_HEADER)
            .map_or(blocks.len(), |at| at + 1);
        blocks.insert(
            after,
            Block {
                tag: TAG_TEXTURE_DATA,
                data,
            },
        );
        self.file.align_blocks();
        Ok(number)
    }

    // ---- frames ----

    /// The record of a frame and the offsets of its items.
    fn frame(&self, clip: u32, frame: usize) -> Result<(usize, Vec<u32>)> {
        let at = self.character_at(clip)?;
        if !matches!(self.data.word(at)?, CLIP | MOVIE) {
            return Err(invalid(format!("character {clip} is not a clip")));
        }
        let count = self.data.at(at + 8)?;
        if frame >= count {
            return Err(invalid(format!(
                "clip {clip} has {count} frame(s), there is no frame {}",
                frame + 1
            )));
        }
        let record = self.data.at(at + 0x0C)? + 8 * frame;
        let items = (self.data).words(self.data.at(record + 4)?, self.data.at(record)?)?;
        Ok((record, items))
    }

    fn set_items(&mut self, record: usize, items: &[u32]) -> Result<()> {
        let to = self.data.push_words(items)?;
        self.data.put(record, items.len() as u32);
        self.data.put(record + 4, to);
        Ok(())
    }

    fn insert_item(&mut self, clip: u32, frame: usize, first: bool, item: &[u32]) -> Result<()> {
        let (record, mut items) = self.frame(clip, frame)?;
        let at = self.data.push_words(item)?;
        items.insert(if first { 0 } else { items.len() }, at);
        self.set_items(record, &items)
    }

    /// Adds empty frames to the end of a clip; returns how many it has.
    pub fn add_frames(&mut self, clip: u32, more: u32) -> Result<u32> {
        let (_, _) = self.frame(clip, 0)?;
        let at = self.character_at(clip)?;
        let count = self.data.at(at + 8)?;
        let mut words = self.data.words(self.data.at(at + 0x0C)?, 2 * count)?;
        if count + more as usize > 1000 {
            return Err(invalid("a clip has from 1 to 1000 frames"));
        }
        words.resize(words.len() + 2 * more as usize, 0);
        let to = self.data.push_words(&words)?;
        self.data.put(at + 8, count as u32 + more);
        self.data.put(at + 0x0C, to);
        Ok(count as u32 + more)
    }

    pub fn add_label(&mut self, clip: u32, frame: usize, name: &str) -> Result<()> {
        check_name(name)?;
        self.frame(clip, frame)?;
        let name = self.data.push_text(name)?;
        self.insert_item(clip, frame, true, &[2, name, LABEL_FLAGS, frame as u32])
    }

    /// Puts `character` in a frame of `clip`, where it stays in the frames
    /// after it. Returns its depth.
    pub fn place(
        &mut self,
        clip: u32,
        frame: usize,
        character: u32,
        placed: &Placed,
    ) -> Result<u32> {
        finite(&placed.matrix)?;
        let frames = match self.characters()?.swap_remove(clip as usize) {
            Some(Character {
                kind: Kind::Clip { frames } | Kind::Movie { frames },
                ..
            }) => frames,
            _ => return Err(invalid(format!("character {clip} is not a clip"))),
        };
        if character == 0 || character as usize >= self.character_count()? {
            return Err(invalid(format!("there is no character {character}")));
        }
        if self.contains(character, clip)? {
            return Err(invalid("a clip cannot be put inside itself"));
        }
        let mut used = HashSet::new();
        for item in frames.iter().flat_map(|f| &f.items) {
            if let ItemKind::Place(p) = &item.kind {
                used.insert(p.depth);
                if !placed.name.is_empty() && p.name == placed.name {
                    return Err(invalid(format!(
                        "clip {clip} already has something called `{}`",
                        placed.name
                    )));
                }
            }
        }
        let depth = match placed.depth {
            Some(depth) if used.contains(&depth) => {
                return Err(invalid(format!("depth {depth} of clip {clip} is in use")));
            }
            Some(depth) => depth,
            None => (used.iter().max().map_or(Some(1), |d| d.checked_add(1)))
                .ok_or_else(|| invalid(format!("clip {clip} has no depth left")))?,
        };
        let mut flags = place::CHARACTER | place::MATRIX;
        let mut name = 0;
        if !placed.name.is_empty() {
            check_name(&placed.name)?;
            name = self.data.push_text(&placed.name)?;
            flags |= place::NAME;
        }
        if placed.tint != u32::MAX {
            flags |= place::COLOUR;
        }
        let m = placed.matrix.map(f32::to_bits);
        self.insert_item(
            clip,
            frame,
            false,
            &[
                3,
                flags,
                depth,
                character,
                m[0],
                m[1],
                m[2],
                m[3],
                m[4],
                m[5],
                placed.tint,
                0,
                0,
                name,
                u32::MAX,
                0,
            ],
        )?;
        Ok(depth)
    }

    /// Is `inner` placed somewhere inside `outer`, or the same?
    fn contains(&self, outer: u32, inner: u32) -> Result<bool> {
        let characters = self.characters()?;
        let mut todo = vec![outer];
        let mut seen = HashSet::new();
        while let Some(id) = todo.pop() {
            if id == inner {
                return Ok(true);
            }
            if !seen.insert(id) {
                continue;
            }
            if let Some(Some(Character {
                kind: Kind::Clip { frames },
                ..
            })) = characters.get(id as usize)
            {
                for item in frames.iter().flat_map(|f| &f.items) {
                    if let ItemKind::Place(p) = &item.kind {
                        todo.extend(p.character);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Every item of `clip` that places something at `depth` with a matrix
    /// of its own, `(frame, offset, place)`, in the order of the frames.
    pub fn placements(&self, clip: u32, depth: u32) -> Result<Vec<(usize, usize, Place)>> {
        let characters = self.characters()?;
        let Some(Some(Character {
            kind: Kind::Clip { frames } | Kind::Movie { frames },
            ..
        })) = characters.get(clip as usize)
        else {
            return Err(invalid(format!("character {clip} is not a clip")));
        };
        let mut out = Vec::new();
        for (number, frame) in frames.iter().enumerate() {
            for item in &frame.items {
                if let ItemKind::Place(p) = &item.kind
                    && p.depth == depth
                {
                    out.push((number, item.at, p.clone()));
                }
            }
        }
        Ok(out)
    }

    /// The depth of the instance `name` of a clip.
    pub fn depth_of(&self, clip: u32, name: &str) -> Result<u32> {
        let characters = self.characters()?;
        if let Some(Some(Character {
            kind: Kind::Clip { frames } | Kind::Movie { frames },
            ..
        })) = characters.get(clip as usize)
        {
            for item in frames.iter().flat_map(|f| &f.items) {
                if let ItemKind::Place(p) = &item.kind
                    && p.name == name
                {
                    return Ok(p.depth);
                }
            }
        }
        Err(invalid(format!("clip {clip} has nothing called `{name}`")))
    }

    /// Moves and sizes what is at `depth`: `change` is put after every
    /// matrix it has in the frames from `frame` until something else is
    /// shown there, so an animation keeps its form. Returns how many items
    /// changed.
    pub fn transform(
        &mut self,
        clip: u32,
        frame: usize,
        depth: u32,
        change: impl Fn(&Matrix) -> Matrix,
    ) -> Result<usize> {
        let all = self.placements(clip, depth)?;
        // The item that put the thing there.
        let first = (all.iter())
            .rposition(|(f, _, p)| *f <= frame && p.character.is_some() && p.flags & 1 == 0)
            .or_else(|| all.iter().position(|(f, _, _)| *f >= frame))
            .ok_or_else(|| {
                invalid(format!(
                    "clip {clip} shows nothing at depth {depth} in frame {}",
                    frame + 1
                ))
            })?;
        let mut changed = 0;
        for (k, (_, at, p)) in all.iter().enumerate().skip(first) {
            if k > first && p.character.is_some() && p.flags & 1 == 0 {
                break;
            }
            if p.flags & place::MATRIX == 0 {
                continue;
            }
            let matrix = change(&p.matrix);
            finite(&matrix)?;
            for (n, value) in matrix.iter().enumerate() {
                self.data.put(at + 0x10 + 4 * n, value.to_bits());
            }
            changed += 1;
        }
        Ok(changed)
    }

    /// Takes what is at `depth` out of every frame of a clip. Returns how
    /// many items went.
    pub fn remove(&mut self, clip: u32, depth: u32) -> Result<usize> {
        let at = self.character_at(clip)?;
        let mut gone = 0;
        for frame in 0..self.data.at(at + 8)? {
            let (record, items) = self.frame(clip, frame)?;
            let mut keep = Vec::new();
            for &item in &items {
                let this = match self.item(item as usize)?.kind {
                    ItemKind::Place(p) => p.depth == depth,
                    ItemKind::Remove { depth: d } => d == depth,
                    _ => false,
                };
                if !this {
                    keep.push(item);
                }
            }
            if keep.len() < items.len() {
                gone += items.len() - keep.len();
                // The list only gets shorter: it can stay where it is.
                let list = self.data.at(record + 4)?;
                for (k, item) in keep.iter().enumerate() {
                    self.data.put(list + 4 * k, *item);
                }
                self.data.put(record, keep.len() as u32);
            }
        }
        match gone {
            0 => Err(invalid(format!("clip {clip} has nothing at depth {depth}"))),
            gone => Ok(gone),
        }
    }

    /// Adds a script to a frame, before or after what it has.
    pub fn add_script(
        &mut self,
        clip: u32,
        frame: usize,
        first: bool,
        script: &Script,
    ) -> Result<()> {
        self.frame(clip, frame)?;
        let code = script.write(&mut self.data, &mut self.constants)?;
        self.insert_item(clip, frame, first, &[1, code])
    }

    /// Puts another script in place of the one at offset `code`.
    pub fn replace_script(&mut self, code: usize, script: &Script) -> Result<()> {
        let at = (self.scripts()?.into_iter())
            .find(|s| s.code == code)
            .ok_or_else(|| invalid(format!("the movie has no script at {code:#x}")))?;
        let new = script.write(&mut self.data, &mut self.constants)?;
        let field = match at.event {
            None if self.data.word(at.item)? == 8 => at.item + 8,
            None => at.item + 4,
            Some(_) => {
                let list = self.data.at(at.item + 0x3C)?;
                let (count, records) = (self.data.at(list)?, self.data.at(list + 4)?);
                (0..count)
                    .map(|k| records + 12 * k + 8)
                    .find(|&f| self.data.at(f).ok() == Some(code))
                    .ok_or_else(|| invalid("the event of the script is gone"))?
            }
        };
        self.data.put(field, new);
        Ok(())
    }
}

fn corners([l, t, r, b]: Bounds) -> Vec<[f32; 2]> {
    vec![[r, b], [l, b], [r, t], [l, t]]
}

/// The head of a texture of a movie that has none, as the 97 files of the
/// game have it (`cursor`).
fn plain_header(title: &str) -> Tg4Header {
    let param = |name_hash, value| Param { name_hash, value };
    Tg4Header {
        version: 3,
        budget_hash: crc32(b"ui"),
        package: format!("ui_{title}"),
        name_hash: 0,
        name: String::new(),
        data_size: 0,
        width: 0,
        height: 0,
        padding: 0,
        surface_count: 1,
        params: vec![
            param(PARAM_FORMAT, ParamValue::Str(String::new())),
            param(PARAM_WRAP, ParamValue::Str("clamp".into())),
            param(PARAM_DATA_SIZE, ParamValue::Int(0)),
        ],
    }
}
