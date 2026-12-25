//! The movie inside an `apx` file: characters, frames, scripts, geometry.
//!
//! # Layout
//!
//! Numbers are little-endian, pointers are offsets in the `apti` block, and
//! everything starts on a word boundary.
//!
//! ```text
//! character   u32 kind, u32 0x09876543, then by kind:
//!   1 shape   f32[4] bounds (left, top, right, bottom), u32 geometry id
//!   2 text    f32[4] bounds, u32 font (character), u32 align, u32 colour,
//!             f32 height, u32 read only, u32 multiline, u32 wrap,
//!             text pointer, variable pointer
//!   3 font    name pointer, u32 glyph count (0: the font is an `ffn` file),
//!             pointer
//!   5 clip    u32 frame count, pointer to the frames, u32
//!   7 image   u32 number of the texture's owner (that of the character)
//!   9 movie   as a clip, then u32 character count, pointer to the list of
//!             their pointers (character 0 is the movie, 0: imported), u32
//!             width, height, milliseconds per frame, import count, pointer
//!             {movie, name, character, 0}, export count, pointer {name,
//!             character}, u32
//! frame       u32 count, pointer to the list of pointers to its items
//! item        1 script {code}, 2 label {name, 0x70000, frame}, 3 place (see
//!             [`Place`]), 4 remove {depth}, 5 background {colour},
//!             8 script before the first frame {character, code}
//! rubi        records: u32 geometry id, u32 size of the record, then
//!             meshes: u32 size, f32[4] colour, two rows of f32[4] from a
//!             point to u and v, u32 texture (from 1, 0: none), u32 0, u32
//!             corners, f32[2] each: a triangle strip
//! ```
//!
//! Read from the 97 files of the game (`godfather2.exe` 1.0.789.0): the
//! structures above, the code ([`code`]) and the texts they point at cover
//! every byte of the 97 `apti` blocks that is not zero.
//!
//! # Editing
//!
//! The loader changes pointers in place, so nothing may be pointed at twice,
//! and the edits of several mods should stay apart. So a movie is never
//! rebuilt: what is new goes to the end of the blocks, and only the words
//! that count and point at it change where they are. A movie that is opened
//! and written is the same byte for byte.

pub mod code;
pub mod compile;
pub mod constants;
pub mod data;
pub mod decompile;
mod edit;
pub mod names;
pub mod ops;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

pub use edit::{ClipRef, NewText, Placed};

use super::apx::{APT_SIGNATURE, AptFile, Block, TAG_APT, TAG_CONSTANTS, TAG_TITLE};
use crate::{Error, Result};
use constants::Constants;
use data::Data;

/// The block with the geometry of the shapes.
pub const TAG_GEOMETRY: [u8; 4] = *b"rubi";

/// Second word of every character.
pub const SIGNATURE: u32 = 0x0987_6543;

pub(super) const SHAPE: u32 = 1;
pub(super) const TEXT: u32 = 2;
pub(super) const FONT: u32 = 3;
pub(super) const CLIP: u32 = 5;
pub(super) const IMAGE: u32 = 7;
pub(super) const MOVIE: u32 = 9;

/// Bits of [`Place::flags`].
pub mod place {
    /// The depth is in use: what is there changes.
    pub const MOVE: u32 = 1;
    pub const CHARACTER: u32 = 2;
    pub const MATRIX: u32 = 4;
    pub const COLOUR: u32 = 8;
    pub const RATIO: u32 = 0x10;
    pub const NAME: u32 = 0x20;
    pub const CLIP_DEPTH: u32 = 0x40;
    pub const EVENTS: u32 = 0x80;
}

/// Left, top, right, bottom.
pub type Bounds = [f32; 4];

/// a, b, c, d, x, y: a point goes to `(a·x + c·y + x, b·x + d·y + y)`.
pub type Matrix = [f32; 6];

pub const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `a` after `b`: where a point of something placed by `b` inside something
/// placed by `a` is.
pub fn combine(a: &Matrix, b: &Matrix) -> Matrix {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

/// What a character is.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Shape {
        bounds: Bounds,
        geometry: u32,
    },
    Text(Text),
    Font {
        name: String,
    },
    Clip {
        frames: Vec<Frame>,
    },
    Image {
        id: u32,
    },
    Movie {
        frames: Vec<Frame>,
    },
    /// A character of another movie.
    Imported {
        movie: String,
        name: String,
    },
}

/// A text field.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub bounds: Bounds,
    /// Number of the font character.
    pub font: u32,
    /// 0 left, 1 right, 2 centre.
    pub align: u32,
    /// 0xAARRGGBB.
    pub colour: u32,
    pub height: f32,
    pub read_only: bool,
    pub multiline: bool,
    pub wrap: bool,
    /// What it shows at first; `$name` is an entry of the string table.
    pub text: String,
    /// Variable of the clip it always shows; empty for none.
    pub variable: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Character {
    pub id: u32,
    /// Offset in the block; 0 for an imported one.
    pub at: usize,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame {
    pub items: Vec<Item>,
}

impl Frame {
    pub fn label(&self) -> Option<&str> {
        self.items.iter().find_map(|i| match &i.kind {
            ItemKind::Label { name } => Some(name.as_str()),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Offset in the block.
    pub at: usize,
    pub kind: ItemKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    /// Runs when the frame is shown; offset of the code.
    Script {
        code: usize,
    },
    Label {
        name: String,
    },
    Place(Place),
    Remove {
        depth: u32,
    },
    Background {
        colour: u32,
    },
    /// Runs once before the first frame, for a class of a character.
    Prepare {
        character: u32,
        code: usize,
    },
}

/// Puts a character at a depth of a clip, or changes what is there.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub flags: u32,
    pub depth: u32,
    pub character: Option<u32>,
    pub matrix: Matrix,
    /// 0xAARRGGBB, multiplies.
    pub tint: u32,
    /// 0xAARRGGBB, adds.
    pub add: u32,
    pub ratio: f32,
    /// Name scripts use.
    pub name: String,
    /// Offset of the code of its events: `(events, key, code)`.
    pub events: Vec<(u32, u32, usize)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    pub movie: String,
    pub name: String,
    pub character: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Export {
    pub name: String,
    pub character: u32,
}

/// One part of a shape: triangles of one colour or picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    pub colour: [f32; 4],
    /// Rows from `(x, y, 0, 1)` to u and v.
    pub uv: [[f32; 4]; 2],
    /// Number of the character of the picture, if it has one.
    pub texture: Option<u32>,
    /// A triangle strip.
    pub corners: Vec<[f32; 2]>,
}

/// An opened movie. [`Flash::file`] puts it back into its `apx` file.
#[derive(Debug, Clone, PartialEq)]
pub struct Flash {
    pub file: AptFile,
    data: Data,
    constants: Constants,
    root: usize,
}

fn bad(at: usize, why: impl Into<String>) -> Error {
    Error::malformed("apx movie", at, why.into())
}

impl Character {
    /// The frames of a clip or of the movie itself.
    pub fn frames(&self) -> Option<&[Frame]> {
        match &self.kind {
            Kind::Clip { frames } | Kind::Movie { frames } => Some(frames),
            _ => None,
        }
    }
}

impl Flash {
    /// Opens the movie of an `apx` resource.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::new(AptFile::parse(bytes)?)
    }

    pub fn new(file: AptFile) -> Result<Self> {
        let block = |tag: [u8; 4]| {
            file.block(tag)
                .map(|b| b.data.as_slice())
                .ok_or_else(|| bad(0, format!("no `{}` block", String::from_utf8_lossy(&tag))))
        };
        let data = Data(block(TAG_APT)?.to_vec());
        if !data.0.starts_with(APT_SIGNATURE) {
            return Err(bad(0, "no signature"));
        }
        let constants = Constants::parse(block(TAG_CONSTANTS)?)?;
        let root = constants.root()?;
        if data.word(root)? != MOVIE || data.word(root + 4)? != SIGNATURE {
            return Err(bad(root, "no movie character"));
        }
        Ok(Self {
            file,
            data,
            constants,
            root,
        })
    }

    /// An empty movie of `frames` frames called `title`.
    pub fn empty(title: &str, frames: u32) -> Result<Self> {
        let mut data = Data([APT_SIGNATURE, b"6\x1a\0"].concat());
        let root = data.push_words(&[
            MOVIE, SIGNATURE, frames, 0, 0, 1, 0, 640, 480, 83, 0, 0, 0, 0, 0,
        ])?;
        let list = data.push_words(&vec![0; 2 * frames as usize])?;
        let characters = data.push_words(&[root])?;
        data.put(root as usize + 0x0C, list);
        data.put(root as usize + 0x18, characters);
        let block = |tag, data| Block { tag, data };
        let mut flash = Self {
            file: AptFile {
                blocks: vec![
                    block(TAG_TITLE, [title.as_bytes(), b"\0"].concat()),
                    block(TAG_APT, Vec::new()),
                    block(TAG_CONSTANTS, Vec::new()),
                ],
            },
            data,
            constants: Constants::new(root),
            root: root as usize,
        };
        flash.file = flash.file()?;
        Ok(flash)
    }

    /// The `apx` file with the movie as it is now.
    pub fn file(&self) -> Result<AptFile> {
        let mut file = self.file.clone();
        let mut data = self.data.clone();
        let mut constants = self.constants.clone();
        if constants.is_changed() {
            let mut lists = Vec::new();
            for script in self.scripts()? {
                code::lists(&self.script(script.code)?, &mut lists);
            }
            let mut uses = Vec::new();
            for (at, count) in lists {
                for at in (0..count).map(|k| at + 4 * k) {
                    uses.push(data.word(at)?);
                    data.put(at, uses.len() as u32 - 1);
                }
            }
            constants = constants.in_order(&uses)?;
        }
        file.set_block(TAG_APT, data.0)?;
        file.set_block(TAG_CONSTANTS, constants.to_bytes())?;
        Ok(file)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.file()?.to_bytes()
    }

    pub fn title(&self) -> String {
        self.file.title().unwrap_or_default()
    }

    pub fn data(&self) -> &Data {
        &self.data
    }

    pub fn constants(&self) -> &Constants {
        &self.constants
    }

    /// Width and height of the picture scripts count in.
    pub fn size(&self) -> Result<(u32, u32)> {
        Ok((
            self.data.word(self.root + 0x1C)?,
            self.data.word(self.root + 0x20)?,
        ))
    }

    /// Milliseconds each frame is shown.
    pub fn frame_time(&self) -> Result<u32> {
        self.data.word(self.root + 0x24)
    }

    pub fn imports(&self) -> Result<Vec<Import>> {
        let (count, list) = (
            self.data.at(self.root + 0x28)?,
            self.data.at(self.root + 0x2C)?,
        );
        let words = self.data.words(list, count.saturating_mul(4))?;
        (words.chunks_exact(4))
            .map(|w| {
                Ok(Import {
                    movie: self.data.text(w[0] as usize)?,
                    name: self.data.text(w[1] as usize)?,
                    character: w[2],
                })
            })
            .collect()
    }

    pub fn exports(&self) -> Result<Vec<Export>> {
        let (count, list) = (
            self.data.at(self.root + 0x30)?,
            self.data.at(self.root + 0x34)?,
        );
        let words = self.data.words(list, count.saturating_mul(2))?;
        (words.chunks_exact(2))
            .map(|w| {
                Ok(Export {
                    name: self.data.text(w[0] as usize)?,
                    character: w[1],
                })
            })
            .collect()
    }

    /// Offsets of the characters; 0 for an imported one.
    pub(super) fn pointers(&self) -> Result<Vec<u32>> {
        let (count, list) = (
            self.data.at(self.root + 0x14)?,
            self.data.at(self.root + 0x18)?,
        );
        self.data.words(list, count)
    }

    pub fn character_count(&self) -> Result<usize> {
        self.data.at(self.root + 0x14)
    }

    /// Every character by its number; `None` for one that is empty.
    pub fn characters(&self) -> Result<Vec<Option<Character>>> {
        let imports = self.imports()?;
        (self.pointers()?.iter().enumerate())
            .map(|(id, &at)| {
                let id = id as u32;
                if at == 0 {
                    return Ok(
                        (imports.iter().find(|i| i.character == id)).map(|i| Character {
                            id,
                            at: 0,
                            kind: Kind::Imported {
                                movie: i.movie.clone(),
                                name: i.name.clone(),
                            },
                        }),
                    );
                }
                Ok(Some(Character {
                    id,
                    at: at as usize,
                    kind: self.kind(at as usize)?,
                }))
            })
            .collect()
    }

    fn kind(&self, at: usize) -> Result<Kind> {
        let d = &self.data;
        if d.word(at + 4)? != SIGNATURE {
            return Err(bad(at, "no character"));
        }
        Ok(match d.word(at)? {
            SHAPE => Kind::Shape {
                bounds: d.floats(at + 8)?,
                geometry: d.word(at + 0x18)?,
            },
            TEXT => Kind::Text(Text {
                bounds: d.floats(at + 8)?,
                font: d.word(at + 0x18)?,
                align: d.word(at + 0x1C)?,
                colour: d.word(at + 0x20)?,
                height: f32::from_bits(d.word(at + 0x24)?),
                read_only: d.word(at + 0x28)? != 0,
                multiline: d.word(at + 0x2C)? != 0,
                wrap: d.word(at + 0x30)? != 0,
                text: d.text_of(at + 0x34)?,
                variable: d.text_of(at + 0x38)?,
            }),
            FONT => Kind::Font {
                name: d.text_of(at + 8)?,
            },
            CLIP => Kind::Clip {
                frames: self.frames(at)?,
            },
            IMAGE => Kind::Image {
                id: d.word(at + 8)?,
            },
            MOVIE => Kind::Movie {
                frames: self.frames(at)?,
            },
            other => return Err(bad(at, format!("character of unknown kind {other}"))),
        })
    }

    fn frames(&self, at: usize) -> Result<Vec<Frame>> {
        let d = &self.data;
        let words = d.words(d.at(at + 0x0C)?, d.at(at + 8)?.saturating_mul(2))?;
        (words.chunks_exact(2))
            .map(|w| {
                let items = (d.words(w[1] as usize, w[0] as usize)?.iter())
                    .map(|&at| self.item(at as usize))
                    .collect::<Result<_>>()?;
                Ok(Frame { items })
            })
            .collect()
    }

    fn item(&self, at: usize) -> Result<Item> {
        let d = &self.data;
        let kind = match d.word(at)? {
            1 => ItemKind::Script {
                code: d.at(at + 4)?,
            },
            2 => ItemKind::Label {
                name: d.text_of(at + 4)?,
            },
            3 => {
                let flags = d.word(at + 4)?;
                let mut events = Vec::new();
                let list = d.at(at + 0x3C)?;
                if list != 0 {
                    let records = d.words(d.at(list + 4)?, d.at(list)?.saturating_mul(3))?;
                    events = (records.chunks_exact(3))
                        .map(|r| (r[0], r[1], r[2] as usize))
                        .collect();
                }
                ItemKind::Place(Place {
                    flags,
                    depth: d.word(at + 8)?,
                    character: match d.word(at + 0x0C)? {
                        u32::MAX => None,
                        id => Some(id),
                    },
                    matrix: d.floats(at + 0x10)?,
                    tint: d.word(at + 0x28)?,
                    add: d.word(at + 0x2C)?,
                    ratio: f32::from_bits(d.word(at + 0x30)?),
                    name: d.text_of(at + 0x34)?,
                    events,
                })
            }
            4 => ItemKind::Remove {
                depth: d.word(at + 4)?,
            },
            5 => ItemKind::Background {
                colour: d.word(at + 4)?,
            },
            8 => ItemKind::Prepare {
                character: d.word(at + 4)?,
                code: d.at(at + 8)?,
            },
            other => return Err(bad(at, format!("frame item of unknown kind {other}"))),
        };
        Ok(Item { at, kind })
    }

    /// Reads the script at offset `code`.
    pub fn script(&self, code: usize) -> Result<Vec<code::Instruction>> {
        code::read(&self.data, code, None)
    }

    /// The meshes of the shape with geometry number `id`.
    pub fn geometry(&self, id: u32) -> Result<Vec<Mesh>> {
        let all = self.geometries()?;
        Ok((all.into_iter().find(|(n, _)| *n == id)).map_or_else(Vec::new, |(_, meshes)| meshes))
    }

    /// The meshes of every shape by its number.
    pub fn geometries(&self) -> Result<Vec<(u32, Vec<Mesh>)>> {
        let raw =
            Data((self.file.block(TAG_GEOMETRY)).map_or_else(Vec::new, |block| block.data.clone()));
        let mut out = Vec::new();
        let mut at = 0;
        while at < raw.len() {
            // Sizes count themselves and what is before them.
            let end = at + raw.at(at + 4)?;
            let mut meshes = Vec::new();
            let mut mesh = at + 8;
            while mesh < end {
                let size = raw.at(mesh)?;
                let count = raw.at(mesh + 0x3C)?;
                // A triangle has room for a fourth corner.
                if size < count.saturating_mul(8).saturating_add(0x40) {
                    return Err(bad(mesh, "a mesh smaller than its corners"));
                }
                meshes.push(Mesh {
                    colour: raw.floats(mesh + 4)?,
                    uv: [raw.floats(mesh + 0x14)?, raw.floats(mesh + 0x24)?],
                    texture: match raw.word(mesh + 0x34)? {
                        0 => None,
                        number => Some(number),
                    },
                    corners: (raw.words(mesh + 0x40, count * 2)?)
                        .chunks_exact(2)
                        .map(|c| [f32::from_bits(c[0]), f32::from_bits(c[1])])
                        .collect(),
                });
                mesh += size;
            }
            if mesh != end || end > raw.len() {
                return Err(bad(at, "a shape whose size does not fit its meshes"));
            }
            out.push((raw.word(at)?, meshes));
            at = end;
        }
        Ok(out)
    }

    /// Every script of the movie: where it runs and the offset of its code,
    /// in the order the loader goes through them.
    pub fn scripts(&self) -> Result<Vec<ScriptAt>> {
        let mut out = Vec::new();
        for character in self.characters()?.into_iter().flatten() {
            let (Kind::Clip { frames } | Kind::Movie { frames }) = &character.kind else {
                continue;
            };
            for (number, frame) in frames.iter().enumerate() {
                for item in &frame.items {
                    let mut add = |code, event| {
                        out.push(ScriptAt {
                            clip: character.id,
                            frame: number,
                            item: item.at,
                            event,
                            code,
                        });
                    };
                    match &item.kind {
                        ItemKind::Script { code } | ItemKind::Prepare { code, .. } => {
                            add(*code, None);
                        }
                        ItemKind::Place(p) => {
                            for (event, _, code) in &p.events {
                                add(*code, Some(*event));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(out)
    }

    /// Reads everything there is and tells what does not fit: used to be
    /// sure an edited movie loads.
    pub fn verify(&self) -> Result<()> {
        let characters = self.characters()?;
        let shapes: HashSet<u32> = (self.geometries()?.into_iter()).map(|(id, _)| id).collect();
        for character in characters.iter().flatten() {
            if matches!(character.kind, Kind::Shape { geometry, .. } if !shapes.contains(&geometry))
            {
                return Err(bad(character.at, "a shape without its geometry"));
            }
            if matches!(&character.kind, Kind::Shape { geometry, .. } if *geometry != character.id)
            {
                return Err(bad(
                    character.at,
                    "a shape whose geometry number is not its own, which the game refuses",
                ));
            }
        }
        // The loader turns every pointer into an address once, and wants the
        // constants in order.
        let mut seen = HashSet::new();
        let mut lists = Vec::new();
        for script in self.scripts()? {
            if !seen.insert(script.code) {
                return Err(bad(script.code, "a script is used twice"));
            }
            code::lists(&self.script(script.code)?, &mut lists);
        }
        if !self.constants.is_changed() {
            let mut next = 0;
            for (at, count) in lists {
                for number in self.data.words(at, count)? {
                    if number != next {
                        return Err(bad(at, "the constants of the scripts are not in order"));
                    }
                    next += 1;
                }
            }
        }
        Ok(())
    }
}

/// Where a script of a movie runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptAt {
    pub clip: u32,
    pub frame: usize,
    /// Offset of the item.
    pub item: usize,
    /// Event bits of a placed clip; `None` for the script of a frame.
    pub event: Option<u32>,
    pub code: usize,
}
