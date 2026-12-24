//! Materials made from scratch by an import: a shader of the game instead of
//! a copy of the replaced model's material, with the maps of the file where
//! their meaning is known.
//!
//! What goes where ([`crate::resource::material_table`] has the parameters of
//! every shader, `docs/analysis/renderer.md` §10.7 the channels):
//!
//! * colour → the base texture, normal map → the normal map;
//! * roughness and metal → the gloss map: blue is the sharpness of the
//!   highlight, taken from the roughness so that the highlight is as wide;
//!   red (how strong) and green (how much it mirrors) have no counterpart in
//!   a rough/metal surface and are an approximation;
//! * emission → only the windows that glow at night (`WindowGlow`); every
//!   other shader of the game has no light of its own;
//! * nothing else has a known place: a warning says so.

use std::collections::{HashMap, HashSet};

use super::model::{
    ImportSummary, added_material, added_texture, fit_picture, plain_picture, see_through,
};
use crate::create::{NewResource, UsedIds};
use crate::export::gltf::AssetSource as _;
use crate::game::{GameAssets, GameInstance};
use crate::hash::crc32;
use crate::resource::material::{Material, ParamEdit, ParamEditValue, ParamValue, TYPE_MATERIAL};
use crate::resource::material_table::{
    self, KindMap, MapUse, MaterialKind, NewMaterial, Transparency,
};
use crate::resource::picture::{self, Purpose, Rgba};
use crate::resource::texture::{self, TYPE_TG4D, TYPE_TG4H, Texture};
use crate::resource::{pixels, tg4};
use crate::scene::SceneMaterial;
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result};

/// Stands for a shader picked by the maps of the file.
pub const AUTO: &str = "auto";

/// A material of the file that is made from scratch.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MaterialChoice {
    /// Name of the material in the file; empty for every material without a
    /// choice of its own.
    #[serde(default)]
    pub material: String,
    /// Shader of the game (the `shaders` list has them), or `auto`: picked by
    /// the maps the file has.
    pub shader: String,
    /// `opaque`, `cutout` or `blend`; as the file says when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transparency: Option<String>,
    /// Values of parameters: `name=1,0.5,0`, `name=tex:<name hash of a texture of the
    /// game>`, or `name=@<picture file>`; for a picture the name may be its
    /// use (base, normal, gloss, detail, detail_normal, detail_gloss, mask).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
}

impl MaterialChoice {
    /// Reads `[material=]shader[:transparency][;param=value]...`.
    pub fn parse(text: &str) -> Result<Self> {
        let mut pieces = text.split(';').map(str::trim);
        let head = pieces.next().unwrap_or_default();
        let (material, shader) = head.rsplit_once('=').unwrap_or(("", head));
        let (shader, transparency) = match shader.split_once(':') {
            Some((s, t)) => (s, Some(t.trim().to_owned())),
            None => (shader, None),
        };
        let choice = Self {
            material: material.trim().to_owned(),
            shader: shader.trim().to_owned(),
            transparency,
            params: pieces
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        choice.check()?;
        Ok(choice)
    }

    /// The choice as [`Self::parse`] reads it.
    pub fn text(&self) -> String {
        let mut out = String::new();
        if !self.material.is_empty() {
            out += &format!("{}=", self.material);
        }
        out += &self.shader;
        if let Some(t) = &self.transparency {
            out += &format!(":{t}");
        }
        for p in &self.params {
            out += &format!(";{p}");
        }
        out
    }

    fn transparency(&self) -> Result<Option<Transparency>> {
        self.transparency.as_deref().map(str::parse).transpose()
    }

    /// Whether the shader and the parameters exist.
    pub fn check(&self) -> Result<()> {
        if self.shader.is_empty() {
            return Err(Error::InvalidArgument(
                "a material from scratch needs a shader; `auto` picks one by the maps of the file"
                    .into(),
            ));
        }
        let transparency = self.transparency()?;
        let kind = (!self.shader.eq_ignore_ascii_case(AUTO))
            .then(|| material_table::find(&self.shader, transparency))
            .transpose()?;
        for p in &self.params {
            let value = Value::parse(p)?;
            if let Some(kind) = kind {
                value.places(kind)?;
            }
        }
        Ok(())
    }
}

/// The choice for material `name`: its own, or the one for all.
pub(super) fn choice_for<'a>(
    choices: &'a [MaterialChoice],
    name: &str,
) -> Option<&'a MaterialChoice> {
    choices
        .iter()
        .find(|c| !c.material.is_empty() && c.material.eq_ignore_ascii_case(name))
        .or_else(|| choices.iter().find(|c| c.material.is_empty()))
}

/// A line of [`MaterialChoice::params`].
enum Value {
    Param(ParamEdit),
    Picture { name: String, file: String },
}

impl Value {
    fn parse(text: &str) -> Result<Self> {
        if let Some((name, value)) = text.split_once('=')
            && let Some(file) = value.trim().strip_prefix('@')
        {
            return Ok(Self::Picture {
                name: name.trim().to_owned(),
                file: file.trim().to_owned(),
            });
        }
        ParamEdit::parse(text).map(Self::Param)
    }

    /// Names of the parameters of `kind` the value goes to.
    fn places(&self, kind: &MaterialKind) -> Result<Vec<String>> {
        let name = match self {
            Self::Param(edit) => {
                let mut probe = kind.material("material");
                let value = match &edit.value {
                    ParamEditValue::Floats(v) => ParamValue::Floats(v.clone()),
                    ParamEditValue::Texture(t) => ParamValue::Texture(*t),
                };
                probe.set(&edit.name, &value, "")?;
                return Ok(vec![edit.name.clone()]);
            }
            Self::Picture { name, .. } => name,
        };
        let maps = kind.maps();
        let places: Vec<String> = maps
            .iter()
            .filter(|m| m.0 == name || m.1.name().eq_ignore_ascii_case(name))
            .map(|m| m.0.to_owned())
            .collect();
        if maps
            .iter()
            .any(|m| places.iter().any(|p| p == m.0) && m.1 == MapUse::Environment)
        {
            return Err(Error::InvalidArgument(format!(
                "{name} takes a cube map: name one of the game's, {name}=tex:<name hash>"
            )));
        }
        if places.is_empty() {
            return Err(Error::InvalidArgument(format!(
                "a material with `{}` has no picture `{name}`; it has {}",
                kind.shader,
                maps.iter()
                    .map(|m| format!("{} ({})", m.0, m.1.name()))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        Ok(places)
    }
}

/// A picture of the file ready for a map.
struct Map {
    name: String,
    picture: Rgba,
}

/// The shader for a surface of the file, by what it has.
fn pick(material: &SceneMaterial, transparency: Transparency) -> &'static str {
    let mirrors = material.metal.is_some_and(|m| m > 0.5);
    let shiny = material.specular.is_some()
        || material.roughness_metal.is_some()
        || material.roughness.is_some_and(|r| r < 0.9);
    match transparency {
        Transparency::Blend => "WindowGlass",
        _ if mirrors => "gf_normal_spec_reflect",
        _ if material.normal.is_some() || shiny => "gf_normal_spec",
        _ => "gf_basic",
    }
}

/// How sharp a highlight the game draws for a roughness: the exponent of a
/// Blinn-Phong highlight as wide as the rough one is 2/r⁴ − 2, the game's is
/// 255·s³.
fn sharpness(roughness: f32) -> f32 {
    let r = roughness.clamp(0.05, 1.0);
    let exponent = (2.0 / r.powi(4) - 2.0).max(0.0);
    (exponent / 255.0).cbrt().min(1.0)
}

/// The gloss map of a rough/metal surface (see the module documentation).
fn gloss_of(rough_metal: Option<Rgba>, roughness: f32, metal: f32) -> Rgba {
    let (w, h, mut pixels) = rough_metal.unwrap_or_else(|| (4, 4, vec![255; 64]));
    for p in pixels.chunks_exact_mut(4) {
        let rough = f32::from(p[1]) / 255.0 * roughness;
        let metal = f32::from(p[2]) / 255.0 * metal;
        let smooth = 1.0 - rough;
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        *p.first_chunk_mut::<4>().expect("four bytes") = [
            byte(smooth.max(metal * 0.5)),
            byte(metal * smooth),
            byte(sharpness(rough)),
            255,
        ];
    }
    (w, h, pixels)
}

/// Multiplies a picture by a linear colour.
fn tinted(mut picture: Rgba, factor: [f32; 4]) -> Rgba {
    if factor.iter().all(|f| (f - 1.0).abs() < 1e-3) {
        return picture;
    }
    // The product of linear light, on sRGB bytes.
    let gamma = factor.map(|f| f.clamp(0.0, 1.0).powf(1.0 / 2.2));
    for p in picture.2.chunks_exact_mut(4) {
        for k in 0..3 {
            p[k] = (f32::from(p[k]) * gamma[k]).round() as u8;
        }
        p[3] = (f32::from(p[3]) * factor[3].clamp(0.0, 1.0)).round() as u8;
    }
    picture
}

/// Puts the light of a surface into the alpha of its base picture, as the
/// windows that glow at night have it, and gives the colour of the light.
fn glow(base: &mut Rgba, emissive: Option<Rgba>, factor: [f32; 3]) -> [f32; 3] {
    let (w, h) = (base.0, base.1);
    let light = match emissive {
        Some((ew, eh, pixels)) => pixels::resize(ew, eh, &pixels, w, h),
        None => vec![255; w * h * 4],
    };
    let mut sum = [0f32; 3];
    for (b, l) in base.2.chunks_exact_mut(4).zip(light.chunks_exact(4)) {
        let c = [0, 1, 2].map(|k| f32::from(l[k]) / 255.0 * factor[k].clamp(0.0, 1.0));
        b[3] = (c[0].max(c[1]).max(c[2]) * 255.0).round() as u8;
        for k in 0..3 {
            sum[k] += c[k];
        }
    }
    let top = sum[0].max(sum[1]).max(sum[2]).max(1e-6);
    sum.map(|s| (s / top).powf(1.0 / 2.2))
}

/// The header of a texture made from scratch.
fn new_header(name: &str, name_hash: u32, package: &str, purpose: Purpose) -> tg4::Tg4Header {
    let mut params = vec![
        tg4::Param {
            name_hash: tg4::PARAM_FORMAT,
            value: tg4::ParamValue::Str(purpose.format().name().to_owned()),
        },
        tg4::Param {
            name_hash: tg4::PARAM_MIPMAP,
            value: tg4::ParamValue::Str("1".into()),
        },
    ];
    if purpose.srgb() {
        params.push(tg4::Param {
            name_hash: tg4::PARAM_COLOR_SPACE,
            value: tg4::ParamValue::Str("sRGB".into()),
        });
    }
    params.push(tg4::Param {
        name_hash: tg4::PARAM_DATA_SIZE,
        value: tg4::ParamValue::Int(0),
    });
    tg4::Tg4Header {
        version: 3,
        budget_hash: 0,
        package: package.to_owned(),
        name_hash,
        name: name.to_owned(),
        data_size: 0,
        width: 4,
        height: 4,
        padding: 0,
        surface_count: 1,
        params,
    }
}

/// The package textures of a stream belong to: its name and hash.
pub(super) fn package_of(game: &GameInstance, stream: usize) -> Result<(String, u32)> {
    let of = |index: usize| -> Result<Option<(String, u32)>> {
        let file = game.open_stream(index)?;
        for (i, r) in file.layout().resources.iter().enumerate() {
            if r.header.type_id == TYPE_TG4H {
                let header = tg4::Tg4Header::parse(&file.resource_data(i)?)?;
                return Ok(Some((header.package, r.header.ids[2])));
            }
        }
        Ok(None)
    };
    if let Some(found) = of(stream)? {
        return Ok(found);
    }
    // A stream without textures: the package of one loaded with it.
    let name = game.streams()[stream].stream_name();
    for parent in game.stream_parents()?.get(&name).into_iter().flatten() {
        let index = game
            .streams()
            .iter()
            .position(|s| s.stream_name().eq_ignore_ascii_case(parent));
        if let Some(index) = index
            && let Some(found) = of(index)?
        {
            return Ok(found);
        }
    }
    let name = "assets_doctor_toolkit";
    Ok((name.to_owned(), crc32(name.as_bytes())))
}

/// Where [`make`] puts what it makes.
pub(super) struct Output<'a> {
    pub workspace: &'a Workspace,
    pub assets: &'a mut GameAssets,
    pub used: &'a mut UsedIds,
    /// Materials of the model being replaced.
    pub current: &'a HashSet<u32>,
    pub package: (String, u32),
    pub seed: &'a str,
    pub additions: &'a mut Vec<NewResource>,
    pub updates: &'a mut Vec<(ResourceKey, Option<Vec<u8>>)>,
    pub summary: &'a mut ImportSummary,
}

impl Output<'_> {
    fn update(&mut self, key: ResourceKey, data: Vec<u8>) {
        if self.updates.iter().all(|(k, _)| *k != key) {
            self.updates.push((key, Some(data)));
        }
    }

    /// A texture for parameters of one use: new pixels for the one an
    /// earlier import made, or a new one. Returns its name hash.
    fn texture(
        &mut self,
        name: &str,
        old: Option<u32>,
        purpose: Purpose,
        srgb: bool,
        mut map: Map,
    ) -> Result<u32> {
        let old = old.and_then(|hash| added_texture(self.workspace, hash));
        let hash = match &old {
            Some(old) => old.texture.header.name_hash,
            None => self.used.allocate(&format!("{}:{name}", self.seed)),
        };
        let mut header = new_header(name, hash, &self.package.0, purpose);
        if srgb != purpose.srgb() {
            header
                .params
                .retain(|p| p.name_hash != tg4::PARAM_COLOR_SPACE);
        }
        fit_picture(&mut map.picture, &header, &map.name, self.summary);
        let (w, h, rgba) = map.picture;
        let made: Texture = texture::from_rgba(&header, w, h, rgba, None)?;
        self.summary.textures_imported += 1;
        let bytes = made.header.to_bytes()?;
        match old {
            Some(old) => {
                self.update(old.header_key, bytes);
                self.update(old.data_key, made.data);
            }
            None => {
                for (type_id, data) in [(TYPE_TG4H, bytes), (TYPE_TG4D, made.data)] {
                    self.additions.push(NewResource::new(
                        type_id,
                        [0, type_id, self.package.1, hash],
                        data,
                        Default::default(),
                    )?);
                }
            }
        }
        Ok(hash)
    }
}

/// A made material.
pub(super) struct Made {
    pub hash: u32,
    pub label: String,
    /// Vertex format and render flags its records need.
    pub format: (Option<u8>, u32),
}

/// Makes material `source` of the file from scratch as `choice` says.
/// `skinned`: it is on parts with bones.
pub(super) fn make(
    source: Option<&SceneMaterial>,
    choice: &MaterialChoice,
    skinned: bool,
    out: &mut Output<'_>,
) -> Result<Made> {
    let nothing = SceneMaterial::default();
    let gm = source.unwrap_or(&nothing);
    let name = if gm.name.trim().is_empty() {
        "material".to_owned()
    } else {
        gm.name.trim().replace('\0', "")
    };
    let decode = |image: &Option<crate::scene::SceneImage>| -> Result<Option<Map>> {
        image
            .as_ref()
            .map(|i| {
                Ok(Map {
                    name: i.name.clone(),
                    picture: i
                        .rgba()
                        .map_err(|e| Error::InvalidArgument(format!("material `{name}`: {e}")))?,
                })
            })
            .transpose()
    };
    let mut warnings = Vec::new();
    let mut base = decode(&gm.base_color)?.map(|m| Map {
        picture: tinted(m.picture, gm.base_color_factor),
        ..m
    });
    let holes = gm.alpha
        && (gm.base_color_factor[3] < 0.98
            || base.as_ref().is_some_and(|b| see_through(&b.picture.2)));
    let wanted = choice.transparency()?;
    let auto = choice.shader.eq_ignore_ascii_case(AUTO);
    let of_file = match (holes, gm.blend) {
        (false, _) => Transparency::Opaque,
        (true, false) => Transparency::Cutout,
        (true, true) => Transparency::Blend,
    };
    let shader = if auto {
        pick(gm, wanted.unwrap_or(of_file))
    } else {
        &choice.shader
    };
    let kind = match material_table::find(shader, wanted.or(Some(of_file))) {
        Ok(kind) => kind,
        // The file wants what the shader cannot do.
        Err(_) if wanted.is_none() => material_table::find(shader, None)?,
        Err(e) => return Err(e),
    };
    if of_file != kind.transparency && wanted.is_none() {
        warnings.push(format!(
            "the file wants it {}, the game has `{}` only {}",
            of_file.name(),
            kind.shader,
            kind.transparency.name()
        ));
    }
    if auto {
        warnings.push(format!(
            "the shader `{}` ({}) was picked by the maps of the file",
            kind.shader,
            kind.transparency.name()
        ));
    }
    if skinned && !kind.records.iter().any(|r| r == "skinned") {
        warnings.push(format!(
            "the game draws no model with bones with `{}`: how it looks is not known",
            kind.shader
        ));
    }

    // The maps of the file by use.
    let mut maps: HashMap<MapUse, Map> = HashMap::new();
    let mut numbers: Vec<(&str, Vec<f32>)> = Vec::new();
    if base.is_none() {
        base = Some(Map {
            name: "colour".into(),
            picture: plain_picture(gm.base_color_factor),
        });
    }
    if let Some(mut base) = base {
        let emits = gm.emissive.is_some() || gm.emissive_factor.iter().any(|f| *f > 0.0);
        if kind.shader == "WindowGlow" {
            let light = decode(&gm.emissive)?.map(|m| m.picture);
            if emits {
                let factor = if gm.emissive_factor == [0.0; 3] {
                    [1.0; 3]
                } else {
                    gm.emissive_factor
                };
                let c = glow(&mut base.picture, light, factor);
                numbers.push(("m_LightColor", vec![c[0], c[1], c[2], 1.0]));
                warnings.push(
                    "its light goes to the alpha of the base texture: the game shows it at night \
                     only"
                        .into(),
                );
            }
        } else if emits && gm.emissive.is_some() {
            warnings.push(format!(
                "its emission is left out: `{}` has no light of its own (`WindowGlow` glows at \
                 night)",
                kind.shader
            ));
        }
        maps.insert(MapUse::Base, base);
    }
    if let Some(normal) = decode(&gm.normal)? {
        maps.insert(MapUse::Normal, normal);
    }
    let gloss = match decode(&gm.specular)? {
        Some(map) => Some(map),
        None if gm.roughness_metal.is_some()
            || gm.roughness.is_some_and(|r| r < 0.98)
            || gm.metal.is_some_and(|m| m > 0.02 && gm.roughness.is_some()) =>
        {
            let packed = decode(&gm.roughness_metal)?;
            let name = packed
                .as_ref()
                .map_or_else(|| "roughness".to_owned(), |m| m.name.clone());
            if kind.takes(MapUse::Gloss) {
                warnings.push(
                    "its roughness and metal became a gloss map: the width of the highlights is \
                     kept, their strength and the reflections are an approximation"
                        .into(),
                );
            }
            Some(Map {
                name,
                picture: gloss_of(
                    packed.map(|m| m.picture),
                    gm.roughness.unwrap_or(1.0),
                    // Metal is 1 for a file with a picture of it, 0 when it
                    // only gives a roughness.
                    gm.metal.unwrap_or(if gm.roughness_metal.is_some() {
                        1.0
                    } else {
                        0.0
                    }),
                ),
            })
        }
        None => None,
    };
    if let Some(gloss) = gloss {
        maps.insert(MapUse::Gloss, gloss);
    }
    if !gm.unused.is_empty() {
        warnings.push(format!(
            "no shader of the game has a known place for its {} map",
            gm.unused.join(", ")
        ));
    }
    for usage in [MapUse::Normal, MapUse::Gloss] {
        if let Some(map) = maps.get(&usage)
            && !kind.takes(usage)
        {
            warnings.push(format!(
                "`{}` has no {} map: the picture `{}` is not used",
                kind.shader,
                usage.name(),
                map.name
            ));
        }
    }

    // An earlier import over the same model: its material and textures get
    // the new contents. A material of that name another model has stays.
    let mut free_name = name.clone();
    let mut old = None;
    for n in 2.. {
        let hash = crc32(free_name.to_ascii_lowercase().as_bytes());
        if out.current.contains(&hash) {
            old = added_material(out.workspace, hash)
                .filter(|(_, m, _)| m.name.eq_ignore_ascii_case(&free_name));
        }
        let taken = !out.used.is_free(hash)
            || added_material(out.workspace, hash).is_some()
            || out.assets.material(hash).is_some();
        if old.is_some() || !taken {
            break;
        }
        free_name = format!("{name}_{n}");
    }
    let mut material: NewMaterial = kind.material(&free_name);
    out.used.insert_id(material.name_hash);
    let old_texture = |param: &str| -> Option<u32> {
        let (_, m, _): &(ResourceKey, Material, Vec<u8>) = old.as_ref()?;
        m.params.iter().find_map(|p| match p.value {
            ParamValue::Texture(t) if p.name == param => Some(t),
            _ => None,
        })
    };

    // Pictures and values the author named come last: they win.
    let mut own: Vec<(Vec<String>, Map)> = Vec::new();
    let mut edits: Vec<ParamEdit> = Vec::new();
    for text in &choice.params {
        let value = Value::parse(text)?;
        let places = value.places(kind)?;
        match value {
            Value::Param(edit) => edits.push(edit),
            Value::Picture { file, .. } => {
                let bytes = std::fs::read(&file).map_err(|e| Error::io(&file, e))?;
                let picture = picture::decode(&bytes)
                    .map_err(|e| Error::InvalidArgument(format!("{file}: {e}")))?;
                own.push((
                    places,
                    Map {
                        name: file,
                        picture,
                    },
                ));
            }
        }
    }
    let table = kind.maps();
    let named = |places: &[String]| -> Vec<KindMap<'_>> {
        table
            .iter()
            .filter(|m| places.iter().any(|p| p == m.0))
            .copied()
            .collect()
    };
    let claimed: Vec<String> = own
        .iter()
        .flat_map(|o| o.0.iter().cloned())
        .chain(edits.iter().map(|e| e.name.clone()))
        .collect();
    let mut textures: Vec<(Vec<KindMap<'_>>, Map)> = Vec::new();
    for usage in MapUse::ALL {
        let Some(map) = maps.remove(&usage) else {
            continue;
        };
        let places: Vec<_> = table
            .iter()
            .filter(|m| m.1 == usage && !claimed.iter().any(|c| c == m.0))
            .copied()
            .collect();
        if !places.is_empty() {
            textures.push((places, map));
        }
    }
    for (places, map) in own {
        textures.push((named(&places), map));
    }
    for (places, map) in textures {
        let (param, usage, purpose, srgb) = places[0];
        // Alpha that says something decides the format of a base picture.
        let purpose = match (usage, purpose) {
            (MapUse::Base, Purpose::Color) if see_through(&map.picture.2) => {
                if kind.transparency == Transparency::Opaque && kind.shader != "WindowGlow" {
                    Purpose::Color
                } else {
                    Purpose::Alpha
                }
            }
            (_, purpose) => purpose,
        };
        let texture_name = format!("{free_name}_{}", usage_name(param, usage));
        let hash = out.texture(&texture_name, old_texture(param), purpose, srgb, map)?;
        for (param, ..) in places {
            material.set(param, &ParamValue::Texture(hash), &texture_name)?;
        }
    }
    for (name, values) in numbers {
        material.set(name, &ParamValue::Floats(values), "(null)")?;
    }
    for edit in edits {
        match edit.value {
            ParamEditValue::Floats(v) => {
                material.set(&edit.name, &ParamValue::Floats(v), "(null)")?;
            }
            ParamEditValue::Texture(t) => {
                material.set(&edit.name, &ParamValue::Texture(t), &format!("{t:08x}"))?;
            }
        }
    }
    let data = material.to_bytes()?;
    match old {
        Some((key, ..)) => {
            out.update(key, data);
            out.summary.materials_updated += 1;
        }
        None => {
            let id = out.used.allocate(&format!("{}:material", out.seed));
            out.additions.push(NewResource::new(
                TYPE_MATERIAL,
                [id; 4],
                data,
                Default::default(),
            )?);
            out.summary.materials_new += 1;
        }
    }
    for w in warnings {
        out.summary
            .warnings
            .push(format!("material `{free_name}`: {w}"));
    }
    Ok(Made {
        hash: material.name_hash,
        label: format!(
            "{free_name} (made: {}, {})",
            kind.shader,
            kind.transparency.name()
        ),
        format: (kind.vertex_format, kind.render_flags),
    })
}

/// What a texture is called after its material.
fn usage_name(param: &str, usage: MapUse) -> String {
    if usage == MapUse::Other {
        param.trim_start_matches("g_").to_owned()
    } else {
        usage.name().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_reads_back_from_its_text() {
        for text in [
            "auto",
            "gf_building",
            "gf_basic:cutout",
            "Old wood=gf_building_detail:opaque;g_BaseTintColor=1,0.5,0.5,1;mask=@/tmp/mask.tga",
        ] {
            assert_eq!(MaterialChoice::parse(text).unwrap().text(), text);
        }
        for (text, says) in [
            ("", "needs a shader"),
            ("phong", "no material of the game"),
            ("gf_building:blend", "only opaque and cutout"),
            ("gf_basic;g_BaseTintColor=1,1,1,1", "no parameter"),
            ("gf_basic;normal=@/tmp/n.png", "g_BaseSampler (base)"),
            ("gf_basic;g_SpecularScale", "write <parameter>"),
            (
                "gf_normal_spec_reflect;environment=@/tmp/sky.png",
                "cube map",
            ),
        ] {
            let e = MaterialChoice::parse(text).unwrap_err().to_string();
            assert!(e.contains(says), "{text}: {e}");
        }
        let choices = ["gf_basic", "Glass=WindowGlass"].map(|t| MaterialChoice::parse(t).unwrap());
        assert_eq!(choice_for(&choices, "glass").unwrap().shader, "WindowGlass");
        assert_eq!(choice_for(&choices, "wood").unwrap().shader, "gf_basic");
        assert!(choice_for(&choices[1..], "wood").is_none());
    }

    #[test]
    fn smoother_surfaces_get_sharper_highlights() {
        assert_eq!(sharpness(1.0), 0.0);
        assert!(sharpness(0.5) > sharpness(0.7));
        assert_eq!(sharpness(0.1), 1.0);
        let (_, _, rough) = gloss_of(None, 1.0, 0.0);
        assert_eq!(rough[..4], [0, 0, 0, 255]);
        let (_, _, chrome) = gloss_of(Some((1, 1, vec![9, 26, 255, 255])), 1.0, 1.0);
        assert!(chrome[0] > 200 && chrome[1] > 200 && chrome[2] == 255);
    }
}
