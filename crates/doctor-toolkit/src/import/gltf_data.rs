//! The document and the binary data of a glTF file, read without trusting it.
//!
//! The readers of the `gltf` crate take the types and ranges of accessors
//! for granted and panic when a file states others (or produce values for
//! ever for a sparse accessor without a buffer view). [`Accessors`] reads
//! the values itself: every type, stride, offset and count is checked before
//! anything is allocated, and the number of values read from one file is
//! bounded by the size of its buffers.

use std::cell::Cell;
use std::path::Path;

use gltf::json;
use gltf::json::accessor::ComponentType::{self, F32, I8, I16, U8, U16, U32};
use gltf::json::accessor::Type;
use gltf::json::validation::Checked;
use serde_json::Value;

use crate::scene::SideFiles;
use crate::{Error, Result};

/// Largest total size of the buffers of a file.
const MAX_BUFFERS: usize = 1 << 30;
/// Values a file may read besides four times its buffers (several parts may
/// share the same vertices).
const EXTRA_VALUES: usize = 16_000_000;
/// Values a file may read from accessors with no data behind them (sparse
/// accessors without a buffer view are zeros).
const MAX_ZEROS: usize = 4_000_000;

/// Extensions this reader handles or can do without: a file that requires
/// one is read, at worst without its effect.
const KNOWN_EXTENSIONS: [&str; 6] = [
    "KHR_texture_transform",
    "KHR_mesh_quantization",
    "KHR_lights_punctual",
    "KHR_texture_basisu",
    "EXT_texture_webp",
    "MSFT_texture_dds",
];

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// A parsed glTF file with its buffers.
pub(crate) struct GltfData {
    pub document: gltf::Document,
    /// The JSON as written: extensions the `gltf` crate does not keep.
    pub raw: Value,
    pub buffers: Vec<Vec<u8>>,
    pub warnings: Vec<String>,
}

/// The checks of the `gltf` crate panic when the positions of a primitive
/// name an accessor the file does not have.
fn check_positions(root: &json::Root) -> Result<()> {
    let positions = Checked::Valid(json::mesh::Semantic::Positions);
    let missing = root
        .meshes
        .iter()
        .flat_map(|m| &m.primitives)
        .filter_map(|p| p.attributes.get(&positions))
        .map(|a| a.value())
        .find(|&a| a >= root.accessors.len());
    match missing {
        Some(a) => Err(invalid(format!("glTF: accessor {a} does not exist"))),
        None => Ok(()),
    }
}

impl GltfData {
    /// Parses a `.glb` or `.gltf` file and loads its buffers.
    pub fn open(bytes: &[u8], base: Option<&Path>) -> Result<Self> {
        let error = |e: &dyn std::fmt::Display| invalid(format!("glTF: {e}"));
        let (text, blob) = if bytes.starts_with(b"glTF") {
            // The `gltf` crate subtracts the header from the length.
            if crate::io::read_u32(bytes, 8, crate::io::Endian::Little)? < 12 {
                return Err(invalid("glTF: bad length in the header"));
            }
            let glb = gltf::binary::Glb::from_slice(bytes).map_err(|e| error(&e))?;
            (glb.json, glb.bin.map(std::borrow::Cow::into_owned))
        } else {
            (std::borrow::Cow::Borrowed(bytes), None)
        };
        let mut raw: Value = serde_json::from_slice(&text).map_err(|e| error(&e))?;
        let mut warnings = Vec::new();
        check_extensions(&mut raw)?;
        name_missing_images(&mut raw);
        drop_unknown_channels(&mut raw, &mut warnings);
        let root: json::Root = json::deserialize::from_value(raw.clone()).map_err(|e| error(&e))?;
        check_positions(&root)?;
        let document = gltf::Document::from_json(root).map_err(|e| error(&e))?;
        let buffers = load_buffers(document.as_json(), blob, base)?;
        if raw.get("extensionsUsed").is_some_and(|used| {
            used.as_array()
                .is_some_and(|l| l.iter().any(|e| e == "KHR_materials_pbrSpecularGlossiness"))
        }) {
            warnings.push(
                "materials with KHR_materials_pbrSpecularGlossiness keep only their name and the \
                 metallic-roughness textures; convert them before exporting to get their colour"
                    .to_owned(),
            );
        }
        Ok(Self {
            document,
            raw,
            buffers,
            warnings,
        })
    }

    pub fn accessors(&self) -> Accessors<'_> {
        let bytes: usize = self.buffers.iter().map(Vec::len).sum();
        Accessors {
            root: self.document.as_json(),
            buffers: &self.buffers,
            values_left: Cell::new(bytes.saturating_mul(4).saturating_add(EXTRA_VALUES)),
            zeros_left: Cell::new(MAX_ZEROS),
            quantized: self
                .raw
                .get("extensionsUsed")
                .and_then(Value::as_array)
                .is_some_and(|l| l.iter().any(|e| e == "KHR_mesh_quantization")),
        }
    }

    /// The bytes of a buffer view.
    pub fn view(&self, index: usize) -> Result<&[u8]> {
        view_bytes(self.document.as_json(), &self.buffers, index).map(|(b, _)| b)
    }

    /// The parent of every node. A hierarchy with a cycle is refused.
    pub fn parents(&self) -> Result<Vec<Option<usize>>> {
        let count = self.document.nodes().len();
        let mut parents: Vec<Option<usize>> = vec![None; count];
        for node in self.document.nodes() {
            for child in node.children() {
                parents[child.index()] = Some(node.index());
            }
        }
        // 0 not seen, 1 on the way up from the current node, 2 reaches a root.
        let mut state = vec![0u8; count];
        for start in 0..count {
            let mut path = Vec::new();
            let mut at = Some(start);
            while let Some(i) = at {
                match state[i] {
                    0 => {
                        state[i] = 1;
                        path.push(i);
                        at = parents[i];
                    }
                    1 => {
                        return Err(invalid(format!(
                            "glTF: node {i} is its own ancestor; the file is damaged"
                        )));
                    }
                    _ => break,
                }
            }
            for i in path {
                state[i] = 2;
            }
        }
        Ok(parents)
    }
}

/// Refuses a file that needs an extension this reader lacks, and takes the
/// ones it can do without off the list (the `gltf` crate refuses them all).
fn check_extensions(raw: &mut Value) -> Result<()> {
    let Some(required) = raw
        .get_mut("extensionsRequired")
        .and_then(Value::as_array_mut)
    else {
        return Ok(());
    };
    required.retain(|e| {
        e.as_str()
            .is_none_or(|e| !KNOWN_EXTENSIONS.contains(&e) && !e.starts_with("KHR_materials_"))
    });
    if required.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = required.iter().filter_map(Value::as_str).collect();
    Err(invalid(format!(
        "glTF: the file needs {}, which is not supported; export it again without compression \
         and extensions",
        names.join(", ")
    )))
}

/// Takes away the animation channels that move no transform of a node: the
/// `pointer` ones of KHR_animation_pointer (visibility, colours) and damaged
/// ones. The `gltf` crate does not check them and panics when they are read.
fn drop_unknown_channels(raw: &mut Value, warnings: &mut Vec<String>) {
    let count = |key: &str| raw.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    let (nodes, accessors) = (count("nodes"), count("accessors"));
    let below = |v: Option<&Value>, n: usize| {
        v.and_then(Value::as_u64)
            .and_then(|i| usize::try_from(i).ok())
            .filter(|&i| i < n)
    };
    let animations = raw.get_mut("animations").and_then(Value::as_array_mut);
    for (i, animation) in animations.into_iter().flatten().enumerate() {
        let samplers = animation
            .get("samplers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let good = |channel: &Value| {
            let target = channel.get("target");
            let path = target.and_then(|t| t.get("path")).and_then(Value::as_str);
            let sampler = below(channel.get("sampler"), samplers.len()).map(|s| &samplers[s]);
            matches!(path, Some("translation" | "rotation" | "scale" | "weights"))
                && below(target.and_then(|t| t.get("node")), nodes).is_some()
                && sampler.is_some_and(|s| {
                    below(s.get("input"), accessors).is_some()
                        && below(s.get("output"), accessors).is_some()
                        && s.get("interpolation").is_none_or(|k| {
                            ["LINEAR", "STEP", "CUBICSPLINE"].iter().any(|n| k == n)
                        })
                })
        };
        let Some(channels) = animation.get_mut("channels").and_then(Value::as_array_mut) else {
            continue;
        };
        let before = channels.len();
        channels.retain(good);
        let dropped = before - channels.len();
        if dropped > 0 {
            let name = animation.get("name").and_then(Value::as_str);
            warnings.push(format!(
                "animation `{}`: {dropped} channel(s) that do not move, turn or scale a node of \
                 the file are skipped",
                name.map_or_else(|| i.to_string(), str::to_owned)
            ));
        }
    }
}

/// Textures whose image is only named by an extension (WebP, KTX2, DDS) get
/// it as their source, those without any an image that cannot be read: the
/// material is then read with a warning instead of the file refused.
fn name_missing_images(raw: &mut Value) {
    let mut missing = Vec::new();
    if let Some(textures) = raw.get_mut("textures").and_then(Value::as_array_mut) {
        for (i, texture) in textures.iter_mut().enumerate() {
            let Some(texture) = texture.as_object_mut() else {
                continue;
            };
            if texture.contains_key("source") {
                continue;
            }
            let source = texture
                .get("extensions")
                .and_then(Value::as_object)
                .and_then(|e| e.values().find_map(|e| e.get("source")).cloned());
            match source {
                Some(source) => {
                    texture.insert("source".into(), source);
                }
                None => missing.push(i),
            }
        }
    }
    if missing.is_empty() {
        return;
    }
    let Some(root) = raw.as_object_mut() else {
        return;
    };
    let images = root
        .entry("images")
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(images) = images.as_array_mut() else {
        return;
    };
    let source = images.len();
    images.push(serde_json::json!({ "name": "(none)", "uri": "" }));
    for i in missing {
        root["textures"][i]["source"] = source.into();
    }
}

fn load_buffers(
    root: &json::Root,
    mut blob: Option<Vec<u8>>,
    base: Option<&Path>,
) -> Result<Vec<Vec<u8>>> {
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    let mut total = 0usize;
    for (i, buffer) in root.buffers.iter().enumerate() {
        let data = match &buffer.uri {
            // Only the first buffer may be the binary chunk (§3.6.1.2).
            None => blob
                .take()
                .ok_or_else(|| invalid("glTF: binary chunk missing"))?,
            Some(uri) => load_uri(uri, base)?,
        };
        let expected = buffer.byte_length.0;
        if (data.len() as u64) < expected {
            return Err(invalid(format!(
                "glTF: buffer {i} has {} bytes, {expected} expected",
                data.len(),
            )));
        }
        total += data.len();
        if total > MAX_BUFFERS {
            return Err(invalid(
                "glTF: more than 1 GB of data; export the model in parts",
            ));
        }
        buffers.push(data);
    }
    Ok(buffers)
}

/// Loads an external file or a data URI; external files lie next to the
/// model or in a folder under it ([`SideFiles`]).
pub(crate) fn load_uri(uri: &str, base: Option<&Path>) -> Result<Vec<u8>> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest
            .split_once(";base64,")
            .ok_or_else(|| invalid("glTF: data URI is not base64"))?;
        return base64_decode(data);
    }
    SideFiles::new(base)
        .read(uri)
        .map_err(|e| invalid(format!("glTF: {e}")))
}

/// The bytes of a buffer view and its stride.
fn view_bytes<'a>(
    root: &json::Root,
    buffers: &'a [Vec<u8>],
    index: usize,
) -> Result<(&'a [u8], Option<usize>)> {
    let bad = || invalid(format!("glTF: buffer view {index} is outside its buffer"));
    let view = root.buffer_views.get(index).ok_or_else(bad)?;
    let start = usize::try_from(view.byte_offset.map_or(0, |o| o.0)).map_err(|_| bad())?;
    let length = usize::try_from(view.byte_length.0).map_err(|_| bad())?;
    let end = start.checked_add(length).ok_or_else(bad)?;
    let bytes = buffers
        .get(view.buffer.value())
        .and_then(|b| b.get(start..end))
        .ok_or_else(bad)?;
    Ok((bytes, view.byte_stride.map(|s| s.0)))
}

fn size_of(kind: ComponentType) -> usize {
    match kind {
        I8 | U8 => 1,
        I16 | U16 => 2,
        U32 | F32 => 4,
    }
}

fn components(kind: Type) -> usize {
    match kind {
        Type::Scalar => 1,
        Type::Vec2 => 2,
        Type::Vec3 => 3,
        Type::Vec4 | Type::Mat2 => 4,
        Type::Mat3 => 9,
        Type::Mat4 => 16,
    }
}

/// One component as an integer (zero for floats).
fn integer(kind: ComponentType, b: &[u8]) -> i64 {
    match kind {
        I8 => i64::from(b[0] as i8),
        U8 => i64::from(b[0]),
        I16 => i64::from(i16::from_le_bytes([b[0], b[1]])),
        U16 => i64::from(u16::from_le_bytes([b[0], b[1]])),
        U32 => i64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        F32 => 0,
    }
}

/// One component as a number; integers `normalized` map to 0…1 or −1…1.
fn number(kind: ComponentType, b: &[u8], normalized: bool) -> f32 {
    if kind == F32 {
        return f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    }
    let v = integer(kind, b) as f32;
    if !normalized {
        return v;
    }
    match kind {
        I8 => (v / 127.0).max(-1.0),
        U8 => v / 255.0,
        I16 => (v / 32767.0).max(-1.0),
        U16 => v / 65535.0,
        _ => v,
    }
}

/// Reads the accessors of a file (see the module).
#[derive(Debug)]
pub(crate) struct Accessors<'a> {
    root: &'a json::Root,
    buffers: &'a [Vec<u8>],
    values_left: Cell<usize>,
    zeros_left: Cell<usize>,
    /// `KHR_mesh_quantization`: positions and texture coordinates may be
    /// integers that are not normalised.
    quantized: bool,
}

impl Accessors<'_> {
    /// Positions, normals, tangents, texture coordinates, translations…:
    /// `N` numbers per value. `what` names the data in errors.
    pub fn floats<const N: usize>(&self, index: usize, what: &str) -> Result<Vec<[f32; N]>> {
        let quantized = self.quantized;
        let kinds: &[ComponentType] = &[F32, I8, U8, I16, U16];
        self.read(index, what, N, kinds, 0.0, |kind, b, normalized| {
            // Without the extension integers are always normalised.
            number(kind, b, normalized || !quantized)
        })
    }

    /// Weights, colours and rotations: integers are always normalised.
    pub fn units<const N: usize>(&self, index: usize, what: &str) -> Result<Vec<[f32; N]>> {
        self.read(index, what, N, &[F32, I8, U8, I16, U16], 0.0, |k, b, _| {
            number(k, b, true)
        })
    }

    /// Data that only exists as floats: matrices and key times.
    pub fn plain<const N: usize>(&self, index: usize, what: &str) -> Result<Vec<[f32; N]>> {
        self.read(index, what, N, &[F32], 0.0, |k, b, _| number(k, b, false))
    }

    /// Vertex indices.
    pub fn indices(&self, index: usize) -> Result<Vec<u32>> {
        let values: Vec<[u32; 1]> =
            self.read(index, "indices", 1, &[U8, U16, U32], 0, |k, b, _| {
                integer(k, b) as u32
            })?;
        Ok(values.into_iter().map(|[v]| v).collect())
    }

    /// Joint numbers of vertices.
    pub fn joints(&self, index: usize, what: &str) -> Result<Vec<[u16; 4]>> {
        self.read(index, what, 4, &[U8, U16], 0, |k, b, _| {
            integer(k, b) as u16
        })
    }

    /// RGBA colours; three-component colours are opaque.
    pub fn colors(&self, index: usize, what: &str) -> Result<Vec<[u8; 4]>> {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let rgb = self
            .root
            .accessors
            .get(index)
            .is_some_and(|a| matches!(a.type_, Checked::Valid(Type::Vec3)));
        Ok(if rgb {
            self.units::<3>(index, what)?
                .into_iter()
                .map(|c| [byte(c[0]), byte(c[1]), byte(c[2]), 255])
                .collect()
        } else {
            self.units::<4>(index, what)?
                .into_iter()
                .map(|c| c.map(byte))
                .collect()
        })
    }

    fn read<T: Copy, const N: usize>(
        &self,
        index: usize,
        what: &str,
        width: usize,
        kinds: &[ComponentType],
        zero: T,
        convert: impl Fn(ComponentType, &[u8], bool) -> T,
    ) -> Result<Vec<[T; N]>> {
        debug_assert_eq!(width, N);
        let bad = |m: String| invalid(format!("glTF: {what} (accessor {index}): {m}"));
        let accessor = self
            .root
            .accessors
            .get(index)
            .ok_or_else(|| bad("missing".into()))?;
        let (Checked::Valid(kind), Checked::Valid(shape)) =
            (&accessor.component_type, &accessor.type_)
        else {
            return Err(bad("unknown data type".into()));
        };
        let (kind, shape) = (kind.0, *shape);
        if components(shape) != N || !kinds.contains(&kind) {
            return Err(bad(format!(
                "{shape:?} of {kind:?} is not a type glTF allows here"
            )));
        }
        let count = usize::try_from(accessor.count.0).unwrap_or(usize::MAX);
        if count == 0 {
            return Err(bad("no values".into()));
        }
        let take = |budget: &Cell<usize>| {
            let left = budget
                .get()
                .checked_sub(count)
                .ok_or_else(|| bad(format!("{count} values are more than the file can hold")))?;
            budget.set(left);
            Ok::<(), Error>(())
        };
        take(&self.values_left)?;
        let part = size_of(kind);
        let size = part * N;
        let normalized = accessor.normalized;
        let value = |b: &[u8]| -> [T; N] {
            std::array::from_fn(|c| convert(kind, &b[c * part..], normalized))
        };
        // The values of `count` elements of `size` bytes from `offset` on.
        let slice = |view: usize, offset: u64, count: usize, size: usize| {
            let (bytes, stride) = view_bytes(self.root, self.buffers, view)?;
            let stride = stride.unwrap_or(size);
            let start = usize::try_from(offset).unwrap_or(usize::MAX);
            let end = (count - 1)
                .checked_mul(stride)
                .and_then(|n| n.checked_add(size))
                .and_then(|n| n.checked_add(start));
            match end.and_then(|end| bytes.get(start..end)) {
                Some(b) if stride >= size => Ok((b, stride)),
                _ => Err(bad(format!("{count} values do not fit buffer view {view}"))),
            }
        };
        let mut out: Vec<[T; N]> = match accessor.buffer_view {
            Some(view) => {
                let offset = accessor.byte_offset.map_or(0, |o| o.0);
                let (bytes, stride) = slice(view.value(), offset, count, size)?;
                bytes.chunks(stride).map(value).collect()
            }
            None => {
                take(&self.zeros_left)?;
                vec![[zero; N]; count]
            }
        };
        if let Some(sparse) = &accessor.sparse {
            let changed = usize::try_from(sparse.count.0).unwrap_or(usize::MAX);
            if changed == 0 || changed > count {
                return Err(bad(format!("{changed} sparse values for {count}")));
            }
            let Checked::Valid(index_kind) = &sparse.indices.component_type else {
                return Err(bad("unknown sparse index type".into()));
            };
            let index_kind = index_kind.0;
            let at = &sparse.indices;
            let (places, step) = slice(
                at.buffer_view.value(),
                at.byte_offset.0,
                changed,
                size_of(index_kind),
            )?;
            let new = &sparse.values;
            let (values, stride) =
                slice(new.buffer_view.value(), new.byte_offset.0, changed, size)?;
            for (place, new) in places.chunks(step).zip(values.chunks(stride)) {
                let place = integer(index_kind, place) as usize;
                *out.get_mut(place)
                    .ok_or_else(|| bad(format!("sparse index {place} of {count}")))? = value(new);
            }
        }
        Ok(out)
    }
}

pub(crate) fn base64_decode(text: &str) -> Result<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let v = value(c).ok_or_else(|| invalid("glTF: bad base64 data"))?;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}
