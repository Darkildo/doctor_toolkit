//! Materials made from scratch: which parameters a shader of the game takes
//! (`data/gf2/materials.toml`, taken from the materials of the game) and the
//! writer of the `material` resource.
//!
//! # Layout
//!
//! ```text
//! 0x00  u32  magic 0x0AA0DEED
//! 0x04  u32  version, 19
//! 0x08  u32  name hash, and again at 0x0C
//! 0x10  u32  0
//! 0x14  u32  flags
//! 0x18  u32  0
//! 0x1C  5 × pass: u32 shader, u8 first parameter, u8 parameters, u16 0
//! 0x44  u16  0
//! 0x46  u16  number of parameters
//! 0x48  3 × {u16 offset, u16 size}: parameter table, data, strings
//! 0x54  12 zero bytes
//! 0x60  parameter table: u32 name hash, u16 type, u16 offset of the value in
//!       the data, u16 offset of the name and u16 of the source in the strings
//!       the data, at the next multiple of 16; vectors aligned to 16 in it
//!       the strings: the name of the material, `(null)`, then source and name
//!       of each parameter, each string once
//! ```
//!
//! [`NewMaterial::to_bytes`] gives back every one of the 9 999 different
//! materials of the game byte for byte.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::hash::crc32;
use crate::io::{self, Endian};
use crate::resource::material::{FLAG_ALPHA_TEST, Material, Param, ParamValue};
use crate::resource::picture::Purpose;
use crate::resource::tg4;
use crate::{Error, Result};

const MAGIC: u32 = 0x0AA0_DEED;
const VERSION: u32 = 19;
const TABLE_AT: usize = 0x60;
/// Source of the numbers of a material.
const NO_SOURCE: &str = "(null)";

/// The built-in textures of the engine, which no stream holds.
pub const BUILT_IN: [(&str, u32); 4] = [
    ("normal", 0x7F00_D6F1),
    ("specular", 0xE993_0443),
    ("color", 0x3D11_5391),
    ("environment", 0x0665_231C),
];

/// How the source of a built-in texture is written in the game's materials.
fn built_in_source(name: &str) -> &str {
    if name == "environment" {
        "x:/assets/_library/textures/runtime_generated/~cubemap.tga"
    } else {
        name
    }
}

/// Whether the pixels behind a material show through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transparency {
    Opaque,
    /// A pixel is there or not (the alpha test).
    Cutout,
    /// Mixed with what is behind it.
    Blend,
}

impl Transparency {
    pub const ALL: [Self; 3] = [Self::Opaque, Self::Cutout, Self::Blend];

    pub fn name(self) -> &'static str {
        match self {
            Self::Opaque => "opaque",
            Self::Cutout => "cutout",
            Self::Blend => "blend",
        }
    }
}

impl std::str::FromStr for Transparency {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|t| t.name().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| {
                Error::InvalidArgument(format!("transparency `{s}`: it is opaque, cutout or blend"))
            })
    }
}

/// What picture a texture parameter takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MapUse {
    /// The colour (and, by shader, a mask or the transparency in its alpha).
    Base,
    Normal,
    /// Highlights: where, how sharp, reflections.
    Gloss,
    /// A second colour laid over the first through a mask.
    Detail,
    DetailNormal,
    DetailGloss,
    Mask,
    /// The surroundings a surface mirrors: a cube map.
    Environment,
    /// Named by its parameter only.
    Other,
}

impl MapUse {
    pub const ALL: [Self; 9] = [
        Self::Base,
        Self::Normal,
        Self::Gloss,
        Self::Detail,
        Self::DetailNormal,
        Self::DetailGloss,
        Self::Mask,
        Self::Environment,
        Self::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Normal => "normal",
            Self::Gloss => "gloss",
            Self::Detail => "detail",
            Self::DetailNormal => "detail_normal",
            Self::DetailGloss => "detail_gloss",
            Self::Mask => "mask",
            Self::Environment => "environment",
            Self::Other => "other",
        }
    }
}

/// One parameter of a [`MaterialKind`].
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct KindParam {
    /// 0 shadow, 1 depth, 2 colour, 3 and 4 the same far away.
    pub pass: u8,
    pub name: String,
    #[serde(flatten)]
    pub value: KindValue,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KindValue {
    /// The most common numbers of the game's materials.
    Numbers(Vec<f32>),
    Map {
        #[serde(rename = "use")]
        usage: MapUse,
        /// Pixel format nearly all of the game's textures there have.
        format: String,
        srgb: bool,
        /// Built-in texture that stands for no picture ([`BUILT_IN`]).
        default: String,
    },
}

/// The materials of the game with one colour shader and transparency.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct MaterialKind {
    /// Shader of the colour pass.
    pub shader: String,
    pub transparency: Transparency,
    /// How many materials of the game are of the kind.
    pub count: usize,
    /// Shaders of the passes, 0 for none.
    pub passes: [u32; 5],
    pub flags: u32,
    /// Format and render flags of the mesh records drawn with it.
    pub vertex_format: Option<u8>,
    pub render_flags: u32,
    /// Kinds of these records (`static`, `rigid`, `skinned`), most common
    /// first.
    pub records: Vec<String>,
    pub params: Vec<KindParam>,
}

/// A texture parameter: its name, what goes there, how it is stored and
/// whether its colours are sRGB.
pub type KindMap<'a> = (&'a str, MapUse, Purpose, bool);

impl MaterialKind {
    /// The texture parameters, each name once.
    pub fn maps(&self) -> Vec<KindMap<'_>> {
        let mut out: Vec<KindMap<'_>> = Vec::new();
        for p in &self.params {
            if let KindValue::Map {
                usage,
                format,
                srgb,
                ..
            } = &p.value
                && out.iter().all(|o| o.0 != p.name)
            {
                let purpose = match tg4::Format::from_name(format) {
                    tg4::Format::Dxt5Nm => Purpose::Normal,
                    tg4::Format::Dxt1a => Purpose::Cutout,
                    tg4::Format::Dxt5 => Purpose::Alpha,
                    _ if *srgb || *usage == MapUse::Base => Purpose::Color,
                    _ => Purpose::Mask,
                };
                out.push((&p.name, *usage, purpose, *srgb));
            }
        }
        out
    }

    /// The numeric parameters, each name once, with their usual values.
    pub fn numbers(&self) -> Vec<(&str, &[f32])> {
        let mut out: Vec<(&str, &[f32])> = Vec::new();
        for p in &self.params {
            if let KindValue::Numbers(v) = &p.value
                && out.iter().all(|o| o.0 != p.name)
            {
                out.push((&p.name, v));
            }
        }
        out
    }

    /// Whether a picture can go to `usage`.
    pub fn takes(&self, usage: MapUse) -> bool {
        self.maps().iter().any(|m| m.1 == usage)
    }

    /// A material of the kind with the usual numbers and the built-in
    /// textures.
    pub fn material(&self, name: &str) -> NewMaterial {
        let mut passes = self.passes.map(|shader| (shader, 0, 0));
        let mut next = 0u8;
        for i in 0..passes.len() {
            let shader = passes[i].0;
            // Two passes with one shader share its parameters.
            if let Some(same) = passes[..i]
                .iter()
                .find(|p| shader != 0 && p.0 == shader && p.2 != 0)
            {
                passes[i] = *same;
                continue;
            }
            let count = self
                .params
                .iter()
                .filter(|p| {
                    let pass = usize::from(p.pass);
                    pass == i || (shader != 0 && self.passes[pass] == shader)
                })
                .count() as u8;
            passes[i] = (shader, next, count);
            next += count;
        }
        NewMaterial {
            name: name.to_owned(),
            name_hash: crc32(name.to_ascii_lowercase().as_bytes()),
            flags: self.flags,
            passes,
            params: self
                .params
                .iter()
                .map(|p| {
                    let (value, source) = match &p.value {
                        KindValue::Numbers(v) => (ParamValue::Floats(v.clone()), NO_SOURCE),
                        KindValue::Map { default, .. } => (
                            ParamValue::Texture(built_in(default).unwrap_or(0)),
                            built_in_source(default),
                        ),
                    };
                    Param {
                        hash: crc32(p.name.to_ascii_lowercase().as_bytes()),
                        name: p.name.clone(),
                        source: source.to_owned(),
                        value,
                    }
                })
                .collect(),
        }
    }
}

/// The name hash of a built-in texture.
pub fn built_in(name: &str) -> Option<u32> {
    BUILT_IN.iter().find(|(n, _)| *n == name).map(|b| b.1)
}

#[derive(serde::Deserialize)]
struct File {
    material: Vec<Entry>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    shader: String,
    transparency: Transparency,
    count: usize,
    passes: String,
    flags: u32,
    vertex_format: Option<u8>,
    #[serde(default)]
    render_flags: u32,
    records: Vec<String>,
    params: Vec<String>,
}

fn param(line: &str) -> Option<KindParam> {
    let mut words = line.split(' ');
    let pass = words.next()?.parse().ok()?;
    let name = words.next()?.to_owned();
    let value = match words.next()? {
        "=" => KindValue::Numbers(words.map(str::parse).collect::<Result<_, _>>().ok()?),
        ":" => {
            let usage = words.next()?;
            let format = words.next()?.to_owned();
            let mut default = words.next()?;
            let srgb = default == "srgb";
            if srgb {
                default = words.next()?;
            }
            KindValue::Map {
                usage: MapUse::ALL.into_iter().find(|u| u.name() == usage)?,
                format,
                srgb,
                default: built_in(default).map(|_| default.to_owned())?,
            }
        }
        _ => return None,
    };
    Some(KindParam { pass, name, value })
}

fn read(text: &str) -> std::result::Result<Vec<MaterialKind>, String> {
    let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
    file.material
        .into_iter()
        .map(|e| {
            let passes: Vec<u32> = e
                .passes
                .split(' ')
                .map(|name| match name {
                    "-" => 0,
                    // Digits stand for a shader whose name is not known.
                    n if n.len() == 8 && u32::from_str_radix(n, 16).is_ok() => {
                        u32::from_str_radix(n, 16).unwrap_or(0)
                    }
                    n => crc32(n.to_ascii_lowercase().as_bytes()),
                })
                .collect();
            Ok(MaterialKind {
                passes: passes
                    .try_into()
                    .map_err(|_| format!("{}: not five passes", e.shader))?,
                params: e
                    .params
                    .iter()
                    .map(|l| param(l).ok_or_else(|| format!("{}: `{l}`", e.shader)))
                    .collect::<std::result::Result<_, _>>()?,
                shader: e.shader,
                transparency: e.transparency,
                count: e.count,
                flags: e.flags,
                vertex_format: e.vertex_format,
                render_flags: e.render_flags,
                records: e.records,
            })
        })
        .collect()
}

/// The kinds of materials the game has, most common first.
pub fn kinds() -> &'static [MaterialKind] {
    static KINDS: LazyLock<Vec<MaterialKind>> = LazyLock::new(|| {
        read(include_str!("../../../../data/gf2/materials.toml")).expect("data/gf2/materials.toml")
    });
    &KINDS
}

/// The kind of a material of the game or of a mod: the same pass shaders,
/// and alpha test or not.
pub fn kind_of(material: &Material) -> Option<&'static MaterialKind> {
    let [depth, colour, low_depth, low_colour] = material.shaders.map(|s| s.0);
    let passes = [material.shadow_shader, depth, colour, low_depth, low_colour];
    let same = || kinds().iter().filter(move |k| k.passes == passes);
    same()
        .find(|k| (k.flags ^ material.flags) & FLAG_ALPHA_TEST == 0)
        .or_else(|| same().next())
}

/// The kind with a colour shader and a transparency; without the latter the
/// most common one of the shader.
pub fn find(shader: &str, transparency: Option<Transparency>) -> Result<&'static MaterialKind> {
    let of_shader: Vec<&MaterialKind> = kinds()
        .iter()
        .filter(|k| k.shader.eq_ignore_ascii_case(shader.trim()))
        .collect();
    if of_shader.is_empty() {
        return Err(Error::InvalidArgument(format!(
            "no material of the game is drawn with the shader `{shader}`; the ones that are \
             listed by `shaders`: {}, ...",
            kinds()
                .iter()
                .filter(|k| k.records.first().is_some_and(|r| r == "static"))
                .take(8)
                .map(|k| k.shader.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let Some(wanted) = transparency else {
        return Ok(of_shader[0]);
    };
    of_shader
        .iter()
        .copied()
        .find(|k| k.transparency == wanted)
        .ok_or_else(|| {
            Error::InvalidArgument(format!(
                "the game has no {} material with `{shader}`, only {}",
                wanted.name(),
                of_shader
                    .iter()
                    .map(|k| k.transparency.name())
                    .collect::<Vec<_>>()
                    .join(" and ")
            ))
        })
}

/// A material to write.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMaterial {
    pub name: String,
    pub name_hash: u32,
    pub flags: u32,
    /// Shader, first parameter and number of parameters of each pass.
    pub passes: [(u32, u8, u8); 5],
    pub params: Vec<Param>,
}

impl NewMaterial {
    /// The material as read from the data of a `material` resource.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let m = Material::parse(data)?;
        let mut passes = [(m.shadow_shader, 0, 0); 5];
        passes[1..].copy_from_slice(&m.shaders);
        let shadow = io::slice(data, 0x20, 2)?;
        (passes[0].1, passes[0].2) = (shadow[0], shadow[1]);
        Ok(Self {
            name: m.name,
            name_hash: m.name_hash,
            flags: m.flags,
            passes,
            params: m.params,
        })
    }

    /// Sets parameter `name` in every pass that takes it; `source` is where
    /// a texture came from.
    pub fn set(&mut self, name: &str, value: &ParamValue, source: &str) -> Result<()> {
        let mut found = false;
        for p in self.params.iter_mut().filter(|p| p.name == name) {
            match (&p.value, value) {
                (ParamValue::Floats(old), ParamValue::Floats(new)) if old.len() == new.len() => {}
                (ParamValue::Texture(_), ParamValue::Texture(_)) => {
                    p.source = source.to_owned();
                }
                (ParamValue::Floats(old), _) => {
                    return Err(Error::InvalidArgument(format!(
                        "parameter {name} of material {} takes {} number(s)",
                        self.name,
                        old.len()
                    )));
                }
                _ => {
                    return Err(Error::InvalidArgument(format!(
                        "parameter {name} of material {} takes a texture",
                        self.name
                    )));
                }
            }
            p.value = value.clone();
            found = true;
        }
        if found {
            return Ok(());
        }
        let mut names: Vec<&str> = self.params.iter().map(|p| p.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        Err(Error::InvalidArgument(format!(
            "material {} has no parameter {name}; it has {}",
            self.name,
            names.join(", ")
        )))
    }

    /// The data of a `material` resource.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let le = Endian::Little;
        let mut strings: Vec<u8> = Vec::new();
        let mut known: HashMap<&str, usize> = HashMap::new();
        let mut table: Vec<u8> = Vec::new();
        let mut data: Vec<u8> = Vec::new();
        let small = |v: usize| {
            u16::try_from(v)
                .map_err(|_| Error::InvalidArgument(format!("material {} is too large", self.name)))
        };
        fn intern<'a>(
            text: &'a str,
            strings: &mut Vec<u8>,
            known: &mut HashMap<&'a str, usize>,
        ) -> Result<usize> {
            if text.contains('\0') {
                return Err(Error::InvalidArgument("string contains a NUL byte".into()));
            }
            Ok(*known.entry(text).or_insert_with(|| {
                let at = strings.len();
                strings.extend_from_slice(text.as_bytes());
                strings.push(0);
                at
            }))
        }
        intern(&self.name, &mut strings, &mut known)?;
        if !self.params.is_empty() {
            intern(NO_SOURCE, &mut strings, &mut known)?;
        }
        for p in &self.params {
            let (kind, words): (u16, Vec<u32>) = match &p.value {
                ParamValue::Floats(v) if (1..=4).contains(&v.len()) => {
                    (v.len() as u16 - 1, v.iter().map(|f| f.to_bits()).collect())
                }
                ParamValue::Texture(hash) => (5, vec![*hash]),
                _ => {
                    return Err(Error::InvalidArgument(format!(
                        "parameter {} of material {} has a value that cannot be written",
                        p.name, self.name
                    )));
                }
            };
            if words.len() > 1 {
                data.resize(data.len().next_multiple_of(16), 0);
            }
            let value_at = data.len();
            for w in words {
                io::put_u32(&mut data, w, le);
            }
            let source = intern(&p.source, &mut strings, &mut known)?;
            let name = intern(&p.name, &mut strings, &mut known)?;
            io::put_u32(&mut table, p.hash, le);
            for v in [usize::from(kind), value_at, name, source] {
                io::put_u16(&mut table, small(v)?, le);
            }
        }
        let table_size = table.len();
        let data_at = (TABLE_AT + table_size).next_multiple_of(16);
        let strings_at = data_at + data.len();

        let mut out = Vec::with_capacity(strings_at + strings.len());
        for v in [
            MAGIC,
            VERSION,
            self.name_hash,
            self.name_hash,
            0,
            self.flags,
            0,
        ] {
            io::put_u32(&mut out, v, le);
        }
        for (shader, first, count) in self.passes {
            io::put_u32(&mut out, shader, le);
            out.extend_from_slice(&[first, count, 0, 0]);
        }
        io::put_u16(&mut out, 0, le);
        for v in [
            self.params.len(),
            TABLE_AT,
            table_size,
            data_at,
            data.len(),
            strings_at,
            strings.len(),
        ] {
            io::put_u16(&mut out, small(v)?, le);
        }
        out.resize(TABLE_AT, 0);
        out.extend_from_slice(&table);
        out.resize(data_at, 0);
        out.extend_from_slice(&data);
        out.extend_from_slice(&strings);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_reads_and_every_kind_makes_a_material() {
        assert!(kinds().len() > 40);
        for kind in kinds() {
            let made = kind.material("Test Material");
            let data = made.to_bytes().unwrap();
            assert_eq!(NewMaterial::parse(&data).unwrap(), made, "{}", kind.shader);
            let read = Material::parse(&data).unwrap();
            assert_eq!(read.name_hash, crc32(b"test material"));
            assert_eq!(
                read.flags & crate::resource::material::FLAG_ALPHA_TEST != 0,
                kind.transparency == Transparency::Cutout,
                "{}",
                kind.shader
            );
            // No parameter is missing its value.
            assert!(
                read.params
                    .iter()
                    .all(|p| p.value != ParamValue::Texture(0) && !p.name.is_empty())
            );
        }
    }

    #[test]
    fn a_kind_is_found_by_shader_and_transparency() {
        let plain = find("GF_Building", None).unwrap();
        assert_eq!(plain.transparency, Transparency::Opaque);
        assert_eq!(
            plain.maps().iter().map(|m| (m.0, m.1)).collect::<Vec<_>>(),
            [
                ("g_materialNormalMap", MapUse::Normal),
                ("g_materialSpecMap", MapUse::Gloss),
                ("g_BaseSampler", MapUse::Base),
                ("g_GlossMapSampler", MapUse::Gloss),
            ]
        );
        assert_eq!(plain.maps()[0].2, Purpose::Normal);
        assert_eq!(plain.maps()[2].2, Purpose::Color);
        assert_eq!(plain.numbers()[1].0, "g_BaseTintColor");
        assert!(find("gf_building", Some(Transparency::Cutout)).is_ok());
        let e = find("gf_building", Some(Transparency::Blend)).unwrap_err();
        assert!(e.to_string().contains("only opaque and cutout"), "{e}");
        let e = find("phong", None).unwrap_err().to_string();
        assert!(e.contains("gf_building"), "{e}");
    }

    #[test]
    fn a_value_goes_to_every_pass_and_has_to_fit() {
        let mut m = find("gf_building", None).unwrap().material("wall");
        m.set("g_BaseSampler", &ParamValue::Texture(7), "wall_base")
            .unwrap();
        assert_eq!(
            m.params
                .iter()
                .filter(|p| p.value == ParamValue::Texture(7) && p.source == "wall_base")
                .count(),
            2
        );
        for (name, value) in [
            ("g_BaseTintColor", ParamValue::Floats(vec![1.0])),
            ("g_BaseTintColor", ParamValue::Texture(1)),
            ("g_BaseSampler", ParamValue::Floats(vec![1.0])),
            ("g_Nothing", ParamValue::Texture(1)),
        ] {
            assert!(m.set(name, &value, "").is_err(), "{name}");
        }
    }
}
