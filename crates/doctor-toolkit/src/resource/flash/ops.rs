//! Edits of a movie as data: what the window, the command line and the MCP
//! server give, and what a movie remembers of its edits.
//!
//! ```json
//! [{"op": "clip", "export": "my_panel", "at": {"clip": "root", "name": "my_panel", "x": 20, "y": 150}},
//!  {"op": "box", "at": {"clip": "my_panel"}, "size": [150, 40], "colour": "#A0102040"},
//!  {"op": "text", "at": {"clip": "my_panel", "x": 4, "y": 2}, "text": "$my_title", "size": [140, 20]},
//!  {"op": "script", "clip": "root", "code": "my_panel._visible = true;"}]
//! ```
//!
//! # The journal
//!
//! The edits a movie got are kept in it, after the constant table: the
//! loader reads the table by its pointer and count and never looks there.
//! Two mods that change one interface file can so be put together: the
//! edits of one are applied to the file of the other ([`edits_since`]).
//! Texture data are not repeated, the journal names the texture.

use serde::{Deserialize, Serialize};

use super::code::Script;
use super::compile::compile;
use super::edit::check_name;
use super::*;

/// Where something goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, default)]
pub struct At {
    /// The clip it goes into: `root`, a number, an exported name, or names
    /// of instances with dots between them.
    pub clip: String,
    /// The frame, from 1, it appears in; it stays in the frames after it.
    pub frame: usize,
    /// What scripts call it by; may be empty.
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    /// Degrees, clockwise.
    pub rotation: f32,
    /// Higher ones are drawn over lower ones; over everything when left out.
    pub depth: Option<u32>,
}

impl Default for At {
    fn default() -> Self {
        Self {
            clip: "root".into(),
            frame: 1,
            name: String::new(),
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation: 0.0,
            depth: None,
        }
    }
}

impl At {
    fn placed(&self) -> Placed {
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        Placed {
            name: self.name.clone(),
            matrix: [
                cos * self.scale_x,
                sin * self.scale_x,
                -sin * self.scale_y,
                cos * self.scale_y,
                self.x,
                self.y,
            ],
            tint: u32::MAX,
            depth: self.depth,
        }
    }
}

/// Which side of its field a text keeps to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Right,
    Center,
}

impl Align {
    pub const ALL: [Self; 3] = [Self::Left, Self::Right, Self::Center];

    pub fn number(self) -> u32 {
        self as u32
    }

    pub fn from_number(number: u32) -> Self {
        *Self::ALL.get(number as usize).unwrap_or(&Self::Left)
    }
}

/// One edit of a movie.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    /// A new empty clip.
    Clip {
        /// Name scripts attach it by and edits call it by.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        export: String,
        #[serde(default = "one")]
        frames: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<At>,
    },
    /// A new text field.
    Text {
        at: At,
        /// What it shows: a text, or `$name` of an entry of the string table.
        #[serde(default)]
        text: String,
        /// Variable of its clip it always shows.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        variable: String,
        /// Width and height of the field.
        size: [f32; 2],
        #[serde(default = "default_font")]
        font: String,
        /// Height of the letters.
        #[serde(default = "default_height")]
        height: f32,
        /// `#RRGGBB` or `#AARRGGBB`.
        #[serde(default = "white")]
        colour: String,
        #[serde(default)]
        align: Align,
        /// Several lines, broken at spaces.
        #[serde(default)]
        wrap: bool,
    },
    /// A new picture.
    Picture {
        at: At,
        /// A .png file; its sides are brought to powers of two.
        image: String,
        /// Width and height on the screen; those of the image when left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<[f32; 2]>,
    },
    /// A rectangle of one colour.
    Box {
        at: At,
        size: [f32; 2],
        #[serde(default = "white")]
        colour: String,
    },
    /// Shows something the movie, or another one, already has.
    Place {
        at: At,
        /// A number, an exported name, or names of instances with dots.
        what: String,
        /// The movie that exports it, when it is another one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        movie: Option<String>,
    },
    /// Moves and sizes an instance. Its animation keeps its form.
    Move {
        #[serde(default = "root")]
        clip: String,
        /// Name of the instance, or `#` and its depth.
        what: String,
        #[serde(default = "one")]
        frame: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale_x: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale_y: Option<f32>,
    },
    /// Takes an instance out of a clip.
    Remove {
        #[serde(default = "root")]
        clip: String,
        /// Name of the instance, or `#` and its depth.
        what: String,
    },
    /// Changes a text field; what is left out stays.
    SetText {
        /// A number, or names of instances with dots.
        what: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<[f32; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        colour: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align: Option<Align>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrap: Option<bool>,
    },
    /// Adds empty frames to the end of a clip.
    Frames {
        #[serde(default = "root")]
        clip: String,
        add: u32,
    },
    /// Gives a frame a name for `gotoAndPlay("name")`.
    Label {
        #[serde(default = "root")]
        clip: String,
        #[serde(default = "one")]
        frame: u32,
        name: String,
    },
    /// Adds a script to a frame (docs/screens.md for the language).
    Script {
        #[serde(default = "root")]
        clip: String,
        #[serde(default = "one")]
        frame: u32,
        /// Before the scripts the frame has, not after them.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        first: bool,
        code: String,
    },
    /// Puts a script in place of one there is.
    ReplaceScript {
        #[serde(default = "root")]
        clip: String,
        #[serde(default = "one")]
        frame: u32,
        /// Which of the scripts of the frame, from 1; events of placed
        /// clips count too, in the order they are listed.
        #[serde(default = "one")]
        number: u32,
        code: String,
    },
}

fn one() -> u32 {
    1
}

fn root() -> String {
    "root".into()
}

fn default_font() -> String {
    DEFAULT_FONT.into()
}

fn default_height() -> f32 {
    14.0
}

fn white() -> String {
    "#FFFFFFFF".into()
}

/// What an edit made: the numbers it was given. Other edits before it give
/// it other ones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Made {
    /// The character it added, or the one it placed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character: Option<u32>,
    /// The depth it placed something at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
    /// Frames the clip had before [`Edit::Frames`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<u32>,
}

/// The font of most texts of the pause menu and the HUD.
pub const DEFAULT_FONT: &str = "Impact LT Std";

/// An embedded texture as it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u16,
    pub height: u16,
    /// DXT5 without mip levels.
    pub data: Vec<u8>,
}

impl Pixels {
    /// Reads a picture file and brings its sides to powers of two.
    pub fn from_png(png: &[u8]) -> Result<Self> {
        let (width, height, rgba) = crate::resource::pixels::decode_png(png)?;
        let side = |n: usize| -> usize {
            let up = n.next_power_of_two();
            // The nearer power, but never less than a DXT block.
            (if up * 3 > n * 4 { up / 2 } else { up }).clamp(4, 2048)
        };
        let (w, h) = (side(width), side(height));
        let rgba = match (w, h) == (width, height) {
            true => rgba,
            false => crate::resource::pixels::resize(width, height, &rgba, w, h),
        };
        let data =
            crate::resource::pixels::encode(&crate::resource::tg4::Format::Dxt5, w, h, &rgba)?;
        Ok(Self {
            width: w as u16,
            height: h as u16,
            data,
        })
    }
}

/// Reads `#RRGGBB` or `#AARRGGBB`.
pub fn parse_colour(text: &str) -> Result<u32> {
    let hex = text.trim().trim_start_matches('#');
    let value = u32::from_str_radix(hex, 16).ok();
    match (value, hex.len()) {
        (Some(v), 6) => Ok(v | 0xFF00_0000),
        (Some(v), 8) => Ok(v),
        _ => Err(Error::InvalidArgument(format!(
            "`{text}` is not a colour: #RRGGBB or #AARRGGBB"
        ))),
    }
}

pub fn colour_text(colour: u32) -> String {
    match colour >> 24 {
        0xFF => format!("#{:06X}", colour & 0xFF_FFFF),
        _ => format!("#{colour:08X}"),
    }
}

/// Fields of the files of the game start this much before their letters.
const FIELD_EDGE: f32 = -2.0;

fn field(size: [f32; 2]) -> Bounds {
    [
        FIELD_EDGE,
        FIELD_EDGE,
        FIELD_EDGE + size[0],
        FIELD_EDGE + size[1],
    ]
}

fn frame_index(frame: usize) -> Result<usize> {
    frame
        .checked_sub(1)
        .ok_or_else(|| Error::InvalidArgument("frames count from 1".into()))
}

impl Flash {
    /// Makes one edit and remembers it in the journal. After an error the
    /// movie may have a part of the edit. `image` gives the
    /// pixels of [`Edit::Picture::image`].
    pub fn apply(
        &mut self,
        edit: &Edit,
        image: &mut dyn FnMut(&str) -> Result<Pixels>,
    ) -> Result<Made> {
        let mut kept = edit.clone();
        let mut made = Made::default();
        match edit {
            Edit::Clip { export, frames, at } => {
                let id = self.add_clip(export, *frames)?;
                made.character = Some(id);
                if let Some(at) = at {
                    made.depth = Some(self.put(at, id)?);
                }
            }
            Edit::Text {
                at,
                text,
                variable,
                size,
                font,
                height,
                colour,
                align,
                wrap,
            } => {
                let text = Text {
                    bounds: field(*size),
                    font: self.font(font)?,
                    align: align.number(),
                    colour: parse_colour(colour)?,
                    height: *height,
                    read_only: true,
                    multiline: *wrap,
                    wrap: *wrap,
                    text: text.clone(),
                    variable: variable.clone(),
                };
                let id = self.add_text(&text)?;
                (made.character, made.depth) = (Some(id), Some(self.put(at, id)?));
            }
            Edit::Picture {
                at,
                image: name,
                size,
            } => {
                let pixels = image(name)?;
                let [w, h] = size.unwrap_or([f32::from(pixels.width), f32::from(pixels.height)]);
                let (id, texture) = self.add_picture([0.0, 0.0, w, h], &pixels)?;
                (made.character, made.depth) = (Some(id), Some(self.put(at, id)?));
                if let Edit::Picture { image, .. } = &mut kept {
                    *image = format!("#{texture}");
                }
            }
            Edit::Box { at, size, colour } => {
                let id = self.add_box([0.0, 0.0, size[0], size[1]], parse_colour(colour)?)?;
                (made.character, made.depth) = (Some(id), Some(self.put(at, id)?));
            }
            Edit::Place { at, what, movie } => {
                let id = match movie {
                    Some(movie) => self.import(movie, what)?,
                    None => self.resolve_any(&ClipRef(what.clone()))?,
                };
                (made.character, made.depth) = (Some(id), Some(self.put(at, id)?));
            }
            Edit::Move {
                clip,
                what,
                frame,
                x,
                y,
                scale_x,
                scale_y,
            } => {
                let clip = self.resolve(&ClipRef(clip.clone()))?;
                let depth = self.depth_named(clip, what)?;
                self.move_to(
                    clip,
                    frame_index(*frame as usize)?,
                    depth,
                    [*x, *y, *scale_x, *scale_y],
                )?;
            }
            Edit::Remove { clip, what } => {
                let clip = self.resolve(&ClipRef(clip.clone()))?;
                let depth = self.depth_named(clip, what)?;
                self.remove(clip, depth)?;
            }
            Edit::SetText {
                what,
                text,
                size,
                font,
                height,
                colour,
                align,
                wrap,
            } => {
                let id = self.resolve_any(&ClipRef(what.clone()))?;
                let Some(Some(Character {
                    kind: Kind::Text(mut new),
                    ..
                })) = self.characters()?.into_iter().nth(id as usize)
                else {
                    return Err(Error::InvalidArgument(format!(
                        "`{what}` is not a text field"
                    )));
                };
                if let Some(v) = text {
                    new.text.clone_from(v);
                }
                if let Some([w, h]) = size {
                    new.bounds[2] = new.bounds[0] + w;
                    new.bounds[3] = new.bounds[1] + h;
                }
                if let Some(v) = font {
                    new.font = self.font(v)?;
                }
                new.height = height.unwrap_or(new.height);
                if let Some(v) = colour {
                    new.colour = parse_colour(v)?;
                }
                new.align = align.map_or(new.align, Align::number);
                if let Some(v) = wrap {
                    (new.wrap, new.multiline) = (*v, *v);
                }
                self.set_text(id, &new)?;
            }
            Edit::Frames { clip, add } => {
                let clip = self.resolve(&ClipRef(clip.clone()))?;
                made.frames = Some(self.add_frames(clip, *add)?.saturating_sub(*add));
            }
            Edit::Label { clip, frame, name } => {
                let clip = self.resolve(&ClipRef(clip.clone()))?;
                self.add_label(clip, frame_index(*frame as usize)?, name)?;
            }
            Edit::Script {
                clip,
                frame,
                first,
                code,
            } => {
                let clip = self.resolve(&ClipRef(clip.clone()))?;
                let script = compile(code)?;
                self.add_script(clip, frame_index(*frame as usize)?, *first, &script)?;
            }
            Edit::ReplaceScript {
                clip,
                frame,
                number,
                code,
            } => {
                let id = self.resolve(&ClipRef(clip.clone()))?;
                let frame = frame_index(*frame as usize)?;
                let script: Script = compile(code)?;
                let at = (self.scripts()?.into_iter())
                    .filter(|s| s.clip == id && s.frame == frame)
                    .nth(number.checked_sub(1).unwrap_or(u32::MAX) as usize)
                    .ok_or_else(|| {
                        Error::InvalidArgument(format!(
                            "frame {} of `{clip}` has no script {number}",
                            frame + 1
                        ))
                    })?;
                self.replace_script(at.code, &script)?;
            }
        }
        self.constants.remember(kept);
        Ok(made)
    }

    fn put(&mut self, at: &At, character: u32) -> Result<u32> {
        let clip = self.resolve(&ClipRef(at.clip.clone()))?;
        self.place(clip, frame_index(at.frame)?, character, &at.placed())
    }

    /// The depth of `name`, or of `#depth`.
    fn depth_named(&self, clip: u32, name: &str) -> Result<u32> {
        match name.strip_prefix('#').map(str::parse) {
            Some(Ok(depth)) => Ok(depth),
            _ => {
                check_name(name)?;
                self.depth_of(clip, name)
            }
        }
    }

    /// Puts an instance at `x`, `y` with these scales; `None` leaves a value.
    fn move_to(
        &mut self,
        clip: u32,
        frame: usize,
        depth: u32,
        [x, y, scale_x, scale_y]: [Option<f32>; 4],
    ) -> Result<()> {
        let all = self.placements(clip, depth)?;
        let now = (all.iter())
            .rfind(|(f, _, p)| *f <= frame && p.flags & place::MATRIX != 0)
            .or_else(|| all.iter().find(|(_, _, p)| p.flags & place::MATRIX != 0))
            .map(|(_, _, p)| p.matrix)
            .ok_or_else(|| {
                Error::InvalidArgument(format!("clip {clip} shows nothing at depth {depth}"))
            })?;
        let length = |a: f32, b: f32| (a * a + b * b).sqrt().max(1e-6);
        let (fx, fy) = (
            scale_x.map_or(1.0, |s| s / length(now[0], now[1])),
            scale_y.map_or(1.0, |s| s / length(now[2], now[3])),
        );
        let (dx, dy) = (x.map_or(0.0, |x| x - now[4]), y.map_or(0.0, |y| y - now[5]));
        self.transform(clip, frame, depth, |m| {
            [
                m[0] * fx,
                m[1] * fx,
                m[2] * fy,
                m[3] * fy,
                m[4] + dx,
                m[5] + dy,
            ]
        })?;
        Ok(())
    }

    /// The edits the movie got from this toolkit, in order.
    pub fn journal(&self) -> &[Edit] {
        &self.constants.journal
    }

    /// The pixels of embedded texture `number`, from 1.
    pub fn pixels(&self, number: usize) -> Result<Pixels> {
        let texture = number
            .checked_sub(1)
            .and_then(|k| self.file.textures().ok()?.into_iter().nth(k))
            .ok_or_else(|| Error::InvalidArgument(format!("there is no texture {number}")))?;
        Ok(Pixels {
            width: texture.header.width,
            height: texture.header.height,
            data: texture.data,
        })
    }
}

/// What was done to `base` to make `target`, when all of it is edits of this
/// toolkit: applied to `base` they give the bytes of `target`. The pictures
/// they name (`#5`) are those of `target` ([`Flash::pixels`]). `None` when
/// the file was changed in another way.
pub fn edits_since(base: &[u8], target: &[u8]) -> Result<Option<Vec<Edit>>> {
    let (mut old, new) = (Flash::parse(base)?, Flash::parse(target)?);
    let Some(edits) = new.journal().strip_prefix(old.journal()) else {
        return Ok(None);
    };
    let edits = edits.to_vec();
    for edit in &edits {
        old.apply(edit, &mut |name| kept_pixels(&new, name))?;
    }
    Ok((old.to_bytes()? == target).then_some(edits))
}

/// The pixels a journal of `flash` names.
pub fn kept_pixels(flash: &Flash, name: &str) -> Result<Pixels> {
    let number = name.strip_prefix('#').and_then(|n| n.parse().ok());
    flash.pixels(
        number.ok_or_else(|| {
            Error::InvalidArgument(format!("`{name}` is not a texture of the movie"))
        })?,
    )
}
