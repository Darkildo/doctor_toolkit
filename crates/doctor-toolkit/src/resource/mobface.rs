//! `mobface`: the player's crew editor ("Mob face") — colour palettes, face
//! sliders and the apparel menus (one resource in `globals_global`).
//!
//! The menus pick parts of the `player` parts database by name (`jacket_classic_op01`),
//! set culling flags (`untuckedShirtCulled`) and colour parameters
//! (`g_tintcolor0`, `g_skintintcolor`) from the palettes. Sliders drive the
//! facial morph targets the `player` blenders name (`headnawd`, `eyesize`).
//!
//! ```text
//! 0x00  "FboM"; u16 version 9, u16 1
//! 0x08  u32 layout version 17, kept in the save; u32 0; u32 size
//! 0x14  ptr, 0x18 u32  menus {*name, *group, *items, u32 count} (16 bytes)
//! 0x1C  ptr, 0x20 u32  sliders {*name, *axes, u32 count} (12 bytes)
//!       axis {u32 axis, *ranges, u32 count}; range {f32 min, f32 max,
//!       *targets, u32 count}; target {*morph name, f32 scale, f32 −1}
//! 0x24  ptr, 0x28 u32  slider links, 32 bytes each: {*slider, *slider,
//!       u32 axis, u32 axis, u32 mode, 3 f32}: one slider limits another
//! 0x2C  ptr, 0x30 u32  palettes {*name, *entries, u32 count}; entry = 12 f32:
//!       four RGB colours 0..255 (tint 0, 1, 2 and a fourth)
//! 0x34  ptr to the strings; 0x38 and 0x40 {ptr, u32}: empty in the game
//! ```
//!
//! An item of a menu is 32 bytes: `{u32 kind, *name, u32 count, *data, *label,
//! *camera, f32 price, u32 flag}`; what `data` is depends on the kind
//! ([`ItemKind`]). The save keeps no names, only the choices in the order of
//! the tree ([`MobFace::saved_looks`]): whoever adds an option, a colour or a
//! slider must raise [`MobFace::layout`], or the game reads an old save by the
//! new tree (`0x009BCAD0`). With another number the game drops the edited
//! looks and shows the default ones.

use serde::Serialize;

use crate::io::{self, Endian};
use crate::{Error, Result};

/// Type id of `mobface` resources.
pub const TYPE_MOBFACE: u32 = crate::hash::sdbm(b"mobface");
const MAGIC: u32 = 0x4D6F_6246;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Palette {
    pub name: String,
    /// Four RGB colours (0..255) per entry.
    pub entries: Vec<[[f32; 3]; 4]>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MorphTarget {
    pub name: String,
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SliderRange {
    pub min: f32,
    pub max: f32,
    pub targets: Vec<MorphTarget>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SliderAxis {
    pub axis: u32,
    pub ranges: Vec<SliderRange>,
}

/// A face slider (two axes on the stick).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slider {
    pub name: String,
    pub axes: Vec<SliderAxis>,
}

/// A top-level menu of the editor.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Menu {
    pub name: String,
    /// `mobface` for the face; the other groups are clothes.
    pub group: String,
    pub items: Vec<Item>,
}

/// An item of a menu.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Text of the item.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Where the camera looks from.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub camera: String,
    pub price: f32,
    /// Colours apply to the parts that name them ([`ItemKind::Part`]).
    pub by_name: bool,
    #[serde(flatten)]
    pub kind: ItemKind,
}

/// What an item of a menu does (`0x009BFBC0`). An item with conditions
/// (`when`) works when every one of them is set ([`ItemKind::Condition`]).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemKind {
    /// 0: wears a part of the `player` database; `colours` is the
    /// [`ItemKind::Colours`] it takes.
    Part {
        part: String,
        when: Vec<String>,
        #[serde(skip_serializing_if = "String::is_empty")]
        colours: String,
    },
    /// 1: hides the parts with this tag.
    Tag { tag: String, when: Vec<String> },
    /// 2: one of the options; the save keeps its number.
    Choice { items: Vec<Item> },
    /// 3: a slider ([`MobFace::sliders`]); the save keeps −1..1 per axis.
    Slider { slider: usize },
    /// 4: an item of a material preset of the `player` database.
    Material {
        preset: String,
        item: String,
        when: Vec<String>,
    },
    /// 5: an option of a choice.
    Option { items: Vec<Item> },
    /// 6: colours; the save keeps the entry of the palette for each.
    Colours { set: String, colours: Vec<Colour> },
    /// 7: a page.
    Page { items: Vec<Item> },
    /// 8: sets a condition.
    Condition { condition: String },
}

/// A colour of an [`ItemKind::Colours`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Colour {
    /// Parameter of the materials.
    pub parameter: String,
    /// Which of the four colours of the entry it takes.
    pub part: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Palette ([`MobFace::palettes`]). The game does not check the number of
    /// the entry against its length (`0x009BFAC0`).
    pub palette: usize,
    pub default: u32,
    /// Always the default one, whatever the save says.
    pub fixed: bool,
}

/// Looks a save has: the player and seven of the crew.
pub const SAVED_LOOKS: usize = 8;

/// One of the looks in the chunk `mobface` of a save.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SavedLook {
    /// The player edited the face; otherwise the game takes the default one.
    pub face: bool,
    /// The same for the clothes.
    pub clothes: bool,
    pub values: Vec<SavedValue>,
}

/// A choice in a [`SavedLook`]: where it is in the menus and what it is.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SavedValue {
    /// Names of the menu and of the items down to the one it belongs to.
    pub path: String,
    #[serde(flatten)]
    pub value: SavedChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedChoice {
    /// The page a menu was left at; −1 none.
    Page(i32),
    Option(u32),
    Slider(f32),
    /// Entry of the palette.
    Colour(u32),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MobFace {
    pub version: u16,
    /// Version of the menus; the game takes a look only from a save with the
    /// same one.
    pub layout: u32,
    pub menus: Vec<Menu>,
    pub sliders: Vec<Slider>,
    pub palettes: Vec<Palette>,
}

struct R<'a>(&'a [u8]);

/// Items in items deeper than this are garbage (the game has 4).
const MAX_DEPTH: usize = 8;

impl R<'_> {
    fn u32(&self, at: usize) -> Result<u32> {
        io::read_u32(self.0, at, Endian::Little)
    }
    fn f32(&self, at: usize) -> Result<f32> {
        self.u32(at).map(f32::from_bits)
    }
    fn string(&self, field: usize) -> Result<String> {
        let at = self.u32(field)? as usize;
        Ok(String::from_utf8_lossy(io::cstr(self.0, at)?).into_owned())
    }
    /// A string that may be missing: a null pointer.
    fn text(&self, field: usize) -> Result<String> {
        match self.u32(field)? {
            0 => Ok(String::new()),
            _ => self.string(field),
        }
    }
    /// The names a list of conditions points to.
    fn names(&self, ptr: usize, count: usize) -> Result<Vec<String>> {
        let (at, n) = self.array(ptr, count, 4)?;
        (0..n).map(|k| self.string(at + 4 * k)).collect()
    }
    /// Index of the entry of `size` bytes at `*field` in the array `of`.
    fn index(&self, field: usize, of: (usize, usize), size: usize) -> Result<usize> {
        let at = self.u32(field)? as usize;
        at.checked_sub(of.0)
            .filter(|o| o % size == 0 && o / size < of.1)
            .map(|o| o / size)
            .ok_or_else(|| Error::malformed("mobface", field, "pointer is not an entry"))
    }
    /// Items at `*ptr`. `left` bounds how many the whole tree may have.
    fn items(&self, ptr: usize, count: usize, depth: usize, left: &mut usize) -> Result<Vec<Item>> {
        let (at, n) = self.array(ptr, count, 32)?;
        *left = (left.checked_sub(n))
            .filter(|_| n == 0 || depth < MAX_DEPTH)
            .ok_or_else(|| Error::malformed("mobface", ptr, "items without end"))?;
        (0..n)
            .map(|k| self.item(at + 32 * k, depth, left))
            .collect()
    }
    fn item(&self, e: usize, depth: usize, left: &mut usize) -> Result<Item> {
        let data = self.u32(e + 12)? as usize;
        let kind = match self.u32(e)? {
            0 => ItemKind::Part {
                part: self.string(data)?,
                when: self.names(data + 4, data + 8)?,
                colours: self.text(data + 12)?,
            },
            1 => ItemKind::Tag {
                tag: self.string(data)?,
                when: self.names(data + 4, data + 8)?,
            },
            2 => ItemKind::Choice {
                items: self.items(e + 12, e + 8, depth + 1, left)?,
            },
            3 => ItemKind::Slider {
                slider: self.index(e + 12, self.array(0x1C, 0x20, 12)?, 12)?,
            },
            4 => ItemKind::Material {
                preset: self.string(data)?,
                item: self.string(data + 4)?,
                when: self.names(data + 8, data + 12)?,
            },
            5 => ItemKind::Option {
                items: self.items(e + 12, e + 8, depth + 1, left)?,
            },
            6 => {
                let palettes = self.array(0x2C, 0x30, 12)?;
                let (at, n) = self.array(data + 4, data + 8, 24)?;
                let colours = (0..n).map(|k| {
                    let c = at + 24 * k;
                    Ok(Colour {
                        parameter: self.string(c)?,
                        part: self.u32(c + 4)?,
                        label: self.text(c + 8)?,
                        palette: self.index(c + 12, palettes, 12)?,
                        default: self.u32(c + 16)?,
                        fixed: self.u32(c + 20)? != 0,
                    })
                });
                ItemKind::Colours {
                    set: self.string(data)?,
                    colours: colours.collect::<Result<_>>()?,
                }
            }
            7 => ItemKind::Page {
                items: self.items(e + 12, e + 8, depth + 1, left)?,
            },
            8 => ItemKind::Condition {
                condition: self.string(data)?,
            },
            kind => {
                let what = format!("item of an unknown kind {kind}");
                return Err(Error::malformed("mobface", e, what));
            }
        };
        Ok(Item {
            name: self.text(e + 4)?,
            label: self.text(e + 16)?,
            camera: self.text(e + 20)?,
            price: self.f32(e + 24)?,
            by_name: self.u32(e + 28)? != 0,
            kind,
        })
    }
    /// `(pointer, count)` of an array of `size`-byte entries, bounds-checked.
    fn array(&self, ptr: usize, count: usize, size: usize) -> Result<(usize, usize)> {
        let at = self.u32(ptr)? as usize;
        let n = self.u32(count)? as usize;
        io::slice(self.0, at, n.saturating_mul(size))?;
        Ok((at, n))
    }
}

impl MobFace {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let r = R(data);
        let magic = r.u32(0)?;
        if magic != MAGIC {
            return Err(Error::BadMagic {
                what: "mobface",
                found: magic,
            });
        }
        let version = io::read_u16(data, 4, Endian::Little)?;
        let layout = r.u32(8)?;
        let mut left = data.len() / 32;
        let (at, n) = r.array(0x14, 0x18, 16)?;
        let menus = (0..n)
            .map(|k| {
                let e = at + 16 * k;
                Ok(Menu {
                    name: r.string(e)?,
                    group: r.string(e + 4)?,
                    items: r.items(e + 8, e + 12, 0, &mut left)?,
                })
            })
            .collect::<Result<_>>()?;
        let (at, n) = r.array(0x1C, 0x20, 12)?;
        let sliders = (0..n)
            .map(|k| {
                let e = at + 12 * k;
                let (axes_at, axes) = r.array(e + 4, e + 8, 12)?;
                let axes = (0..axes)
                    .map(|a| {
                        let x = axes_at + 12 * a;
                        let (ranges_at, ranges) = r.array(x + 4, x + 8, 16)?;
                        let ranges = (0..ranges)
                            .map(|q| {
                                let g = ranges_at + 16 * q;
                                let (t_at, t) = r.array(g + 8, g + 12, 12)?;
                                Ok(SliderRange {
                                    min: r.f32(g)?,
                                    max: r.f32(g + 4)?,
                                    targets: (0..t)
                                        .map(|i| {
                                            Ok(MorphTarget {
                                                name: r.string(t_at + 12 * i)?,
                                                scale: r.f32(t_at + 12 * i + 4)?,
                                            })
                                        })
                                        .collect::<Result<_>>()?,
                                })
                            })
                            .collect::<Result<_>>()?;
                        Ok(SliderAxis {
                            axis: r.u32(x)?,
                            ranges,
                        })
                    })
                    .collect::<Result<_>>()?;
                Ok(Slider {
                    name: r.string(e)?,
                    axes,
                })
            })
            .collect::<Result<_>>()?;
        let (at, n) = r.array(0x2C, 0x30, 12)?;
        let palettes = (0..n)
            .map(|k| {
                let e = at + 12 * k;
                let (p, count) = r.array(e + 4, e + 8, 48)?;
                let entries = (0..count)
                    .map(|i| {
                        let mut c = [[0f32; 3]; 4];
                        for (j, colour) in c.iter_mut().enumerate() {
                            for (k, v) in colour.iter_mut().enumerate() {
                                *v = r.f32(p + 48 * i + 12 * j + 4 * k)?;
                            }
                        }
                        Ok(c)
                    })
                    .collect::<Result<_>>()?;
                Ok(Palette {
                    name: r.string(e)?,
                    entries,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            version,
            layout,
            menus,
            sliders,
            palettes,
        })
    }

    /// The looks in the chunk `mobface` of a save (`0x009BCA90`): `None` when
    /// the save is of other menus, whose looks the game drops (`0x009BCAD0`).
    ///
    /// The chunk is `{u32 layout, u32 faces edited, u32 clothes edited}`, a
    /// bit per look, and [`SAVED_LOOKS`] looks, each a word per menu, choice,
    /// axis of a slider and colour in the order of the menus.
    pub fn saved_looks(&self, chunk: &[u8]) -> Result<Option<Vec<SavedLook>>> {
        let word = |at: usize| io::read_u32(chunk, at, Endian::Little);
        let (faces, clothes) = (word(4)?, word(8)?);
        let mut slots = Vec::new();
        for menu in &self.menus {
            slots.push((menu.name.clone(), SavedChoice::Page(0)));
            self.saved_slots(&menu.items, &menu.name, &mut slots);
        }
        if word(0)? != self.layout || chunk.len() != 12 + SAVED_LOOKS * 4 * slots.len() {
            return Ok(None);
        }
        let look = |n: usize| {
            let first = 12 + n * 4 * slots.len();
            let values = slots.iter().enumerate().map(|(k, (path, kind))| {
                let raw = word(first + 4 * k)?;
                Ok(SavedValue {
                    path: path.clone(),
                    value: match kind {
                        SavedChoice::Page(_) => SavedChoice::Page(raw as i32),
                        SavedChoice::Option(_) => SavedChoice::Option(raw),
                        SavedChoice::Slider(_) => SavedChoice::Slider(f32::from_bits(raw)),
                        SavedChoice::Colour(_) => SavedChoice::Colour(raw),
                    },
                })
            });
            Ok(SavedLook {
                face: faces >> n & 1 != 0,
                clothes: clothes >> n & 1 != 0,
                values: values.collect::<Result<_>>()?,
            })
        };
        (0..SAVED_LOOKS).map(look).collect::<Result<_>>().map(Some)
    }

    /// What of `items` a look in the save has a word for, in its order.
    fn saved_slots(&self, items: &[Item], path: &str, out: &mut Vec<(String, SavedChoice)>) {
        for item in items {
            let path = format!("{path}/{}", item.name);
            match &item.kind {
                ItemKind::Choice { .. } => out.push((path, SavedChoice::Option(0))),
                ItemKind::Slider { slider } => {
                    let slider = &self.sliders[*slider];
                    for axis in 0..slider.axes.len() {
                        let path = format!("{path}{}/{axis}", slider.name);
                        out.push((path, SavedChoice::Slider(0.0)));
                    }
                }
                ItemKind::Colours { colours, .. } => {
                    for colour in colours {
                        let path = format!("{path}/{}", colour.parameter);
                        out.push((path, SavedChoice::Colour(0)));
                    }
                }
                ItemKind::Page { items } => self.saved_slots(items, &path, out),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_small_image_and_rejects_garbage() {
        let mut d = vec![0u8; 0x100];
        let put =
            |d: &mut Vec<u8>, at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut d, 0, MAGIC);
        d[4] = 9;
        // One palette "skin" with one entry at 0x60; strings at 0xC0.
        d[0xC0..0xC5].copy_from_slice(b"skin\0");
        put(&mut d, 0x2C, 0x50);
        put(&mut d, 0x30, 1);
        put(&mut d, 0x50, 0xC0);
        put(&mut d, 0x54, 0x60);
        put(&mut d, 0x58, 1);
        for i in 0..12 {
            put(&mut d, 0x60 + 4 * i, (i as f32).to_bits());
        }
        let m = MobFace::parse(&d).unwrap();
        assert_eq!(m.version, 9);
        assert_eq!(m.palettes[0].name, "skin");
        assert_eq!(m.palettes[0].entries[0][3], [9.0, 10.0, 11.0]);
        assert!(MobFace::parse(&d[..8]).is_err());

        // A menu with a page of a choice, a slider and a colour.
        d.resize(0x300, 0);
        d[0xD0..0xD5].copy_from_slice(b"menu\0");
        d[0xD8..0xDD].copy_from_slice(b"part\0");
        d[0xE0..0xE3].copy_from_slice(b"on\0");
        put(&mut d, 8, 17);
        let words: &[(usize, &[u32])] = &[
            (0x14, &[0x100, 1, 0x110, 1]),
            // The menu; the slider with one axis.
            (0x100, &[0xD0, 0xD0, 0x120, 1]),
            (0x110, &[0xD0, 0x2E0, 1]),
            // Page, then choice, slider and colours.
            (0x120, &[7, 0xD8, 3, 0x140]),
            (0x140, &[2, 0xD8, 1, 0x1A0]),
            (0x160, &[3, 0, 0, 0x110]),
            (0x180, &[6, 0xD8, 0, 0x200]),
            // The option: a condition and a part that needs it.
            (0x1A0, &[5, 0, 2, 0x1C0]),
            (0x1C0, &[8, 0, 0, 0x210]),
            (0x1E0, &[0, 0, 0, 0x220]),
            (0x200, &[0xC0, 0x240, 1]),
            (0x210, &[0xE0]),
            (0x220, &[0xD8, 0x210, 1, 0xC0]),
            (0x240, &[0xC0, 2, 0, 0x50, 5, 1]),
        ];
        for (at, values) in words {
            for (k, v) in values.iter().enumerate() {
                put(&mut d, at + 4 * k, *v);
            }
        }
        let m = MobFace::parse(&d).unwrap();
        assert_eq!((m.layout, m.sliders.len()), (17, 1));
        let ItemKind::Page { items } = &m.menus[0].items[0].kind else {
            panic!("{:?}", m.menus)
        };
        let ItemKind::Choice { items: options } = &items[0].kind else {
            panic!("{items:?}")
        };
        let ItemKind::Option { items: worn } = &options[0].kind else {
            panic!("{options:?}")
        };
        let part = ItemKind::Part {
            part: "part".into(),
            when: vec!["on".into()],
            colours: "skin".into(),
        };
        assert_eq!(worn[1].kind, part);
        let colour = Colour {
            parameter: "skin".into(),
            part: 2,
            label: String::new(),
            palette: 0,
            default: 5,
            fixed: true,
        };
        let colours = ItemKind::Colours {
            set: "skin".into(),
            colours: vec![colour],
        };
        assert_eq!(items[2].kind, colours);

        // The save: four words per look.
        let mut chunk = vec![0u8; 12 + SAVED_LOOKS * 16];
        put(&mut chunk, 0, 17);
        put(&mut chunk, 4, 1);
        put(&mut chunk, 8, 2);
        for (k, v) in [u32::MAX, 3, 0.5f32.to_bits(), 7].into_iter().enumerate() {
            put(&mut chunk, 12 + 4 * k, v);
        }
        let looks = m.saved_looks(&chunk).unwrap().unwrap();
        assert_eq!(looks.len(), SAVED_LOOKS);
        assert_eq!((looks[0].face, looks[0].clothes), (true, false));
        assert_eq!((looks[1].face, looks[1].clothes), (false, true));
        let values: Vec<_> = looks[0].values.iter().map(|v| v.value).collect();
        let expected = [
            SavedChoice::Page(-1),
            SavedChoice::Option(3),
            SavedChoice::Slider(0.5),
            SavedChoice::Colour(7),
        ];
        assert_eq!(values, expected);
        assert_eq!(looks[0].values[1].path, "menu/part/part");
        // Another version of the menus, or another tree.
        put(&mut chunk, 0, 16);
        assert_eq!(m.saved_looks(&chunk).unwrap(), None);
        put(&mut chunk, 0, 17);
        chunk.truncate(12 + SAVED_LOOKS * 12);
        assert_eq!(m.saved_looks(&chunk).unwrap(), None);
        for i in 0..d.len() {
            let mut c = d.clone();
            c[i] ^= 0x5A;
            let _ = MobFace::parse(&c);
        }
    }
}
