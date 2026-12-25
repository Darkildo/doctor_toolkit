//! A material as a document: its name, the shader of each pass and the
//! parameters by name, textures by the name of the texture.
//!
//! ```json
//! {
//!   "name": "brick_wall",
//!   "shaders": { "depth": "gf_depth", "color": "gf_building", ... },
//!   "params": [
//!     { "name": "g_BaseSampler", "passes": ["color"], "texture": "brick_d#9f021eb1", "source": "x:/.../brick_d_tdf.xml" },
//!     { "name": "g_BaseTintColor", "passes": ["color"], "value": [1, 1, 1, 1] }
//!   ]
//! }
//! ```
//!
//! The resource holds a list of parameters per shader; a parameter that
//! several passes take with one value is one line here. What the names do
//! not say is written next to them: the hash of a name that is not its
//! CRC-32, flags without a known meaning, ranges of parameters no shader
//! explains.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::tree::{Bits, Real, bits};
use super::{Files, hash_of};
use crate::resource::material::{FLAG_ALPHA_TEST, Param, ParamValue};
use crate::resource::material_table::{BUILT_IN, NewMaterial, built_in};
use crate::resource::shading;
use crate::{Error, Result};

/// The passes in the order of the resource.
const PASSES: [&str; 5] = ["shadow", "depth", "color", "low_depth", "low_color"];
/// What the game's materials have as the source of a parameter with numbers.
const NO_SOURCE: &str = "(null)";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialDoc {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name_hash: Option<Bits>,
    /// Pixels are cut out by the alpha of the base texture.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    alpha_test: bool,
    /// The other flags; their meaning is not known.
    #[serde(default, skip_serializing_if = "Bits::is_zero")]
    flags: Bits,
    shaders: Shaders,
    /// First parameter and number of parameters of each pass, when they are
    /// not simply the parameters that name the pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ranges: Option<[[u8; 2]; 5]>,
    params: Vec<ParamDoc>,
}

/// The shader of each pass; one that is left out is not drawn.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shaders {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shadow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    depth: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    low_depth: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    low_color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParamDoc {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hash: Option<Bits>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    passes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<Numbers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    texture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

/// One number, or 2 to 4.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Numbers {
    One(Real),
    Many(Vec<Real>),
}

fn shader_text(hash: u32) -> Option<String> {
    (hash != 0).then(|| match shading::shader(hash) {
        Some(shader) => shader.name.to_owned(),
        None => format!("#{hash:08x}"),
    })
}

fn shader_hash(text: Option<&String>) -> u32 {
    text.map_or(0, |t| bits(t).unwrap_or_else(|| hash_of(t)))
}

/// A texture as `name#hash`: the hash says which one it is, the name — of
/// the file it was made from — is for the reader. The hash is left out when
/// it is the one of the name (textures made by the toolkit) and for the
/// built-in textures.
fn texture_text(hash: u32, source: &str) -> String {
    if let Some((name, _)) = BUILT_IN.iter().find(|(_, h)| *h == hash) {
        return (*name).to_owned();
    }
    let file = source.rsplit(['/', '\\']).next().unwrap_or(source);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let name = stem.strip_suffix("_tdf").unwrap_or(stem);
    if name.is_empty() || name.contains('#') {
        format!("#{hash:08x}")
    } else if hash_of(name) == hash && built_in(name).is_none() && !is_picture(name) {
        name.to_owned()
    } else {
        format!("{name}#{hash:08x}")
    }
}

/// Whether a texture is written as the path of a file.
fn is_picture(text: &str) -> bool {
    Path::new(text).extension().is_some_and(|e| {
        ["png", "dds"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

/// The hash of a texture written as `name#hash` (the hash decides), as the
/// path of a picture among the sources, or as a name: a built-in texture,
/// one of the project or the game, else one the toolkit made (its hash is
/// the one of its name).
fn texture_hash(text: &str, files: &dyn Files) -> Result<u32> {
    if let Some((_, hash)) = text.rsplit_once('#') {
        return bits(&format!("#{hash}")).ok_or_else(|| {
            Error::InvalidArgument(format!("`{text}`: 8 hexadecimal digits come after #"))
        });
    }
    if is_picture(text) {
        return files.picture(text).ok_or_else(|| {
            Error::InvalidArgument(format!(
                "`{text}`: no texture of the project is built from this file"
            ))
        });
    }
    if let Some(hash) = built_in(text) {
        return Ok(hash);
    }
    Ok(files.texture(text)?.unwrap_or_else(|| hash_of(text)))
}

impl MaterialDoc {
    pub fn of(material: &NewMaterial) -> Self {
        let mut shaders = Shaders::default();
        for (slot, pass) in [
            &mut shaders.shadow,
            &mut shaders.depth,
            &mut shaders.color,
            &mut shaders.low_depth,
            &mut shaders.low_color,
        ]
        .into_iter()
        .zip(&material.passes)
        {
            *slot = shader_text(pass.0);
        }
        let mut doc = Self {
            name: material.name.clone(),
            name_hash: (hash_of(&material.name) != material.name_hash)
                .then_some(Bits(material.name_hash)),
            alpha_test: material.flags & FLAG_ALPHA_TEST != 0,
            flags: Bits(material.flags & !FLAG_ALPHA_TEST),
            shaders,
            ranges: None,
            params: merged(material),
        };
        // Parameters the passes do not explain stay in the order they have.
        let read = doc.to_material(&super::NoFiles);
        if !read.is_ok_and(|m| m.passes == material.passes && same(&m.params, &material.params)) {
            doc.ranges = Some(material.passes.map(|p| [p.1, p.2]));
            doc.params = material
                .params
                .iter()
                .map(|p| param_doc(p, Vec::new()))
                .collect();
        }
        doc
    }

    pub fn to_material(&self, files: &dyn Files) -> Result<NewMaterial> {
        let s = &self.shaders;
        let shaders = [&s.shadow, &s.depth, &s.color, &s.low_depth, &s.low_color]
            .map(|t| shader_hash(t.as_ref()));
        let mut params = Vec::new();
        let mut passes = shaders.map(|shader| (shader, 0u8, 0u8));
        if let Some(ranges) = &self.ranges {
            for (pass, [first, count]) in passes.iter_mut().zip(ranges) {
                (pass.1, pass.2) = (*first, *count);
                if usize::from(*first) + usize::from(*count) > self.params.len() {
                    return Err(Error::InvalidArgument(format!(
                        "`ranges`: {first} + {count} is more than the {} parameter(s)",
                        self.params.len()
                    )));
                }
            }
            for p in &self.params {
                params.push(p.to_param(files)?);
            }
        } else {
            let mut wanted: Vec<[bool; 5]> = Vec::new();
            for p in &self.params {
                let mut of = [false; 5];
                for name in &p.passes {
                    let at = PASSES.iter().position(|n| n == name).ok_or_else(|| {
                        Error::InvalidArgument(format!(
                            "parameter {}: no pass `{name}`; the passes are {}",
                            p.name,
                            PASSES.join(", ")
                        ))
                    })?;
                    of[at] = true;
                }
                if of == [false; 5] {
                    return Err(Error::InvalidArgument(format!(
                        "parameter {}: `passes` says which shaders take it ({})",
                        p.name,
                        PASSES.join(", ")
                    )));
                }
                wanted.push(of);
            }
            for i in 0..5 {
                // Two passes with one shader share its parameters.
                if let Some(first) = passes[..i]
                    .iter()
                    .find(|p| p.0 == shaders[i] && p.0 != 0 && p.2 != 0)
                {
                    passes[i] = *first;
                    continue;
                }
                let first = params.len();
                for (p, of) in self.params.iter().zip(&wanted) {
                    let taken = (0..5).any(|k| {
                        of[k] && (k == i || (shaders[i] != 0 && shaders[k] == shaders[i]))
                    });
                    if taken {
                        params.push(p.to_param(files)?);
                    }
                }
                let small = |n: usize| {
                    u8::try_from(n).map_err(|_| {
                        Error::InvalidArgument(format!(
                            "material {} has more than 255 parameters",
                            self.name
                        ))
                    })
                };
                passes[i] = (shaders[i], small(first)?, small(params.len() - first)?);
            }
        }
        Ok(NewMaterial {
            name: self.name.clone(),
            name_hash: self.name_hash.map_or_else(|| hash_of(&self.name), |h| h.0),
            flags: self.flags.0 | if self.alpha_test { FLAG_ALPHA_TEST } else { 0 },
            passes,
            params,
        })
    }
}

impl ParamDoc {
    fn to_param(&self, files: &dyn Files) -> Result<Param> {
        let bad = |why: &str| Error::InvalidArgument(format!("parameter {}: {why}", self.name));
        let (value, source) = match (&self.value, &self.texture) {
            (Some(Numbers::One(v)), None) => (ParamValue::Floats(vec![v.0]), NO_SOURCE),
            (Some(Numbers::Many(v)), None) if (2..=4).contains(&v.len()) => (
                ParamValue::Floats(v.iter().map(|v| v.0).collect()),
                NO_SOURCE,
            ),
            (Some(Numbers::Many(_)), None) => return Err(bad("a value has 1 to 4 numbers")),
            (None, Some(name)) => (
                ParamValue::Texture(texture_hash(name, files).map_err(|e| bad(&e.to_string()))?),
                "",
            ),
            _ => return Err(bad("give either `value` or `texture`")),
        };
        Ok(Param {
            hash: self.hash.map_or_else(|| hash_of(&self.name), |h| h.0),
            name: self.name.clone(),
            source: self.source.clone().unwrap_or_else(|| source.to_owned()),
            value,
        })
    }
}

fn param_doc(p: &Param, passes: Vec<String>) -> ParamDoc {
    let (value, texture, usual) = match &p.value {
        ParamValue::Floats(v) => {
            let numbers = match v.as_slice() {
                [one] => Numbers::One(Real(*one)),
                many => Numbers::Many(many.iter().map(|v| Real(*v)).collect()),
            };
            (Some(numbers), None, NO_SOURCE)
        }
        ParamValue::Texture(hash) => (None, Some(texture_text(*hash, &p.source)), ""),
        ParamValue::Unknown(_) => (None, None, ""),
    };
    ParamDoc {
        name: p.name.clone(),
        hash: (hash_of(&p.name) != p.hash).then_some(Bits(p.hash)),
        passes,
        value,
        texture,
        source: (p.source != usual).then(|| p.source.clone()),
    }
}

/// Compared by the bits of the numbers.
fn same(a: &[Param], b: &[Param]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| param_doc(a, Vec::new()) == param_doc(b, Vec::new()))
}

/// The parameters of all passes, each value once, in an order that keeps the
/// order of every pass.
fn merged(material: &NewMaterial) -> Vec<ParamDoc> {
    let mut out: Vec<ParamDoc> = Vec::new();
    let mut ranges: Vec<(u8, u8, Vec<String>)> = Vec::new();
    for (pass, name) in material.passes.iter().zip(PASSES) {
        let shared = ranges
            .iter_mut()
            .find(|r| pass.2 != 0 && (r.0, r.1) == (pass.1, pass.2));
        match shared {
            Some(r) => r.2.push(name.to_owned()),
            None => ranges.push((pass.1, pass.2, vec![name.to_owned()])),
        }
    }
    for (first, count, names) in ranges {
        let first = usize::from(first);
        let list = material
            .params
            .get(first..first + usize::from(count))
            .unwrap_or_default();
        let mut at = 0;
        for p in list {
            let one = param_doc(p, Vec::new());
            let found = out[at..].iter().position(|o| {
                *o == ParamDoc {
                    passes: o.passes.clone(),
                    ..one.clone()
                }
            });
            match found {
                Some(n) => {
                    at += n + 1;
                    out[at - 1].passes.extend(names.iter().cloned());
                }
                None => {
                    out.insert(
                        at,
                        ParamDoc {
                            passes: names.clone(),
                            ..one
                        },
                    );
                    at += 1;
                }
            }
        }
    }
    out
}

pub fn read(data: &[u8]) -> Result<MaterialDoc> {
    Ok(MaterialDoc::of(&NewMaterial::parse(data)?))
}

#[cfg(test)]
mod tests {
    use super::super::{Document as _, NoFiles};
    use super::*;
    use crate::resource::material_table::{Transparency, find, kinds};

    #[test]
    fn every_kind_of_material_reads_back() {
        for kind in kinds() {
            let made = kind.material("Test Material");
            let doc = MaterialDoc::of(&made);
            assert!(doc.ranges.is_none(), "{}", kind.shader);
            assert_eq!(doc.to_material(&NoFiles).unwrap(), made, "{}", kind.shader);
        }
    }

    #[test]
    fn a_value_of_two_passes_is_one_line_and_two_values_are_two() {
        let mut m = find("gf_building", Some(Transparency::Cutout))
            .unwrap()
            .material("wall");
        let doc = MaterialDoc::of(&m);
        let tint = |doc: &MaterialDoc| {
            doc.params
                .iter()
                .filter(|p| p.name == "g_BaseTintColor")
                .count()
        };
        assert_eq!(tint(&doc), 1);
        let i = m
            .params
            .iter()
            .position(|p| p.name == "g_BaseTintColor")
            .unwrap();
        m.params[i].value = ParamValue::Floats(vec![0.5, 1.0, 1.0, 1.0]);
        let doc = MaterialDoc::of(&m);
        assert_eq!(tint(&doc), 2);
        assert_eq!(doc.to_material(&NoFiles).unwrap(), m);
        // Ranges nothing explains are written down.
        m.passes[4].2 = 1;
        let doc = MaterialDoc::of(&m);
        assert!(doc.ranges.is_some());
        assert_eq!(doc.to_material(&NoFiles).unwrap(), m);
    }

    #[test]
    fn a_texture_is_a_name_a_hash_or_a_file() {
        struct One;
        impl Files for One {
            fn picture(&self, path: &str) -> Option<u32> {
                (path == "tg4h/new.png").then_some(0x1234)
            }
            fn texture(&self, name: &str) -> Result<Option<u32>> {
                Ok((name == "brick").then_some(0x77))
            }
        }
        assert_eq!(texture_hash("Wall", &One).unwrap(), hash_of("wall"));
        assert_eq!(texture_hash("brick", &One).unwrap(), 0x77);
        assert_eq!(texture_hash("normal", &One).unwrap(), 0x7F00_D6F1);
        assert_eq!(texture_hash("#0000000a", &One).unwrap(), 10);
        assert_eq!(texture_hash("any#0000000a", &One).unwrap(), 10);
        assert!(texture_hash("any#a", &One).is_err());
        assert_eq!(texture_hash("tg4h/new.png", &One).unwrap(), 0x1234);
        assert!(texture_hash("tg4h/other.png", &One).is_err());
        assert_eq!(texture_text(hash_of("wall"), "x:\\a/Wall.tga"), "Wall");
        assert_eq!(texture_text(5, "x:/a/wall_c_tdf.xml"), "wall_c#00000005");
        assert_eq!(texture_text(hash_of("normal"), "normal"), "normal#218568e4");
        assert_eq!(texture_text(5, ""), "#00000005");
    }

    #[test]
    fn mistakes_are_named() {
        let made = find("gf_building", None).unwrap().material("wall");
        let good = MaterialDoc::of(&made);
        let text = String::from_utf8(good.to_text().unwrap()).unwrap();
        for (from, to, says) in [
            (
                "\"passes\": [\"color\"",
                "\"passes\": [\"colour\"",
                "colour",
            ),
            ("\"value\": 1", "\"texture\": \"x\", \"value\": 1", "either"),
            ("\"params\"", "\"parms\"", "parms"),
        ] {
            assert!(text.contains(from), "{text}");
            let changed = text.replacen(from, to, 1);
            let e = super::super::tree::read_text::<MaterialDoc>(changed.as_bytes())
                .and_then(|d| d.to_material(&NoFiles))
                .unwrap_err()
                .to_string();
            assert!(e.contains(says), "{e}");
        }
    }
}
