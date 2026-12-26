//! DirectDraw Surface (DDS) files for TG4 textures.
//!
//! TG4 data is stored in DDS order already (faces or slices, each with its
//! mip chain from largest to smallest), so conversion only adds or strips the
//! 128-byte DDS header.
//!
//! Reading also takes what other tools write: files with a DX10 header, BC5
//! normal maps (`ATI2`; stored as `DXT5_NM`) and 24 and 32-bit colours in
//! any channel order (stored as `RGBA8`). Compressions the game has no
//! format for — BC2 (`DXT3`), BC4 and BC7 — are unpacked
//! ([`DdsImage::recoded`]); whoever uses them packs them again in a format
//! of the game.
//!
//! Byte order of `L8A8` and `RGBA8` texels is assumed to follow Direct3D 9
//! (`A8L8`, `A8R8G8B8`); it has not been confirmed against the game.

use std::borrow::Cow;

use crate::io::{self, Endian};
use crate::resource::pixels;
use crate::resource::tg4::{Format, Kind, Tg4Header};
use crate::{Error, Result};

const MAGIC: &[u8; 4] = b"DDS ";
const HEADER_SIZE: u32 = 124;
const PIXEL_FORMAT_SIZE: u32 = 32;
/// Magic plus header.
pub const PREFIX_SIZE: usize = 128;
/// The extended header after it (`DDS_HEADER_DXT10`).
const DX10_SIZE: usize = 20;

const DDSD_CAPS: u32 = 0x1;
const DDSD_HEIGHT: u32 = 0x2;
const DDSD_WIDTH: u32 = 0x4;
const DDSD_PITCH: u32 = 0x8;
const DDSD_PIXELFORMAT: u32 = 0x1000;
const DDSD_MIPMAPCOUNT: u32 = 0x2_0000;
const DDSD_LINEARSIZE: u32 = 0x8_0000;
const DDSD_DEPTH: u32 = 0x80_0000;

const DDPF_ALPHAPIXELS: u32 = 0x1;
const DDPF_ALPHA: u32 = 0x2;
const DDPF_FOURCC: u32 = 0x4;
const DDPF_RGB: u32 = 0x40;
const DDPF_LUMINANCE: u32 = 0x2_0000;

const DDSCAPS_COMPLEX: u32 = 0x8;
const DDSCAPS_TEXTURE: u32 = 0x1000;
const DDSCAPS_MIPMAP: u32 = 0x40_0000;
const DDSCAPS2_CUBEMAP_ALL_FACES: u32 = 0xFE00;
const DDSCAPS2_VOLUME: u32 = 0x20_0000;

/// Pixel format fields of a DDS header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PixelFormat {
    flags: u32,
    four_cc: [u8; 4],
    bits: u32,
    masks: [u32; 4],
}

fn pixel_format(format: &Format) -> Result<PixelFormat> {
    let four_cc = |code: &[u8; 4]| PixelFormat {
        flags: DDPF_FOURCC,
        four_cc: *code,
        bits: 0,
        masks: [0; 4],
    };
    let masked = |flags, bits, masks| PixelFormat {
        flags,
        four_cc: [0; 4],
        bits,
        masks,
    };
    Ok(match format {
        Format::Dxt1c | Format::Dxt1a => four_cc(b"DXT1"),
        Format::Dxt5 | Format::Dxt5Nm => four_cc(b"DXT5"),
        Format::L8 => masked(DDPF_LUMINANCE, 8, [0xFF, 0, 0, 0]),
        Format::A8 => masked(DDPF_ALPHA, 8, [0, 0, 0, 0xFF]),
        Format::L8A8 => masked(DDPF_LUMINANCE | DDPF_ALPHAPIXELS, 16, [0xFF, 0, 0, 0xFF00]),
        Format::Rgba8 => masked(
            DDPF_RGB | DDPF_ALPHAPIXELS,
            32,
            [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000],
        ),
        Format::Other(name) => {
            return Err(Error::InvalidArgument(format!(
                "no DDS mapping for format {name}"
            )));
        }
    })
}

/// Writes a DDS file with the texture described by `header` and its `tg4d` data.
pub fn write(header: &Tg4Header, data: &[u8]) -> Result<Vec<u8>> {
    let format = header.format();
    let pf = pixel_format(&format)?;
    let expected = header.expected_data_size()?;
    if data.len() != expected {
        return Err(Error::InvalidArgument(format!(
            "texture data has {} byte(s), the header implies {expected}",
            data.len()
        )));
    }
    let (width, height) = (header.width as u32, header.height as u32);
    let mips = header.mip_count() as u32;
    let compressed = pf.flags & DDPF_FOURCC != 0;
    let mut flags = DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PIXELFORMAT;
    flags |= if compressed {
        DDSD_LINEARSIZE
    } else {
        DDSD_PITCH
    };
    let pitch = if compressed {
        format
            .surface_size(width as usize, height as usize)
            .unwrap_or(0) as u32
    } else {
        width * pf.bits / 8
    };
    let mut caps = DDSCAPS_TEXTURE;
    let mut caps2 = 0;
    let mut depth = 0;
    if mips > 1 {
        flags |= DDSD_MIPMAPCOUNT;
        caps |= DDSCAPS_MIPMAP | DDSCAPS_COMPLEX;
    }
    match header.kind() {
        Kind::Flat => {}
        Kind::Cube => {
            caps |= DDSCAPS_COMPLEX;
            caps2 |= DDSCAPS2_CUBEMAP_ALL_FACES;
        }
        Kind::Volume => {
            flags |= DDSD_DEPTH;
            caps |= DDSCAPS_COMPLEX;
            caps2 |= DDSCAPS2_VOLUME;
            depth = header.layer_count() as u32;
        }
    }

    let le = Endian::Little;
    let mut out = Vec::with_capacity(PREFIX_SIZE + data.len());
    out.extend_from_slice(MAGIC);
    for value in [
        HEADER_SIZE,
        flags,
        height,
        width,
        pitch,
        depth,
        if mips > 1 { mips } else { 0 },
    ] {
        io::put_u32(&mut out, value, le);
    }
    out.resize(out.len() + 11 * 4, 0);
    io::put_u32(&mut out, PIXEL_FORMAT_SIZE, le);
    io::put_u32(&mut out, pf.flags, le);
    out.extend_from_slice(&pf.four_cc);
    io::put_u32(&mut out, pf.bits, le);
    for mask in pf.masks {
        io::put_u32(&mut out, mask, le);
    }
    for value in [caps, caps2, 0, 0, 0] {
        io::put_u32(&mut out, value, le);
    }
    debug_assert_eq!(out.len(), PREFIX_SIZE);
    out.extend_from_slice(data);
    Ok(out)
}

/// The parts of a DDS file needed to import it as a TG4 texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdsImage<'a> {
    /// The format family. DXT1 files read as [`Format::Dxt1c`] and DXT5 files as
    /// [`Format::Dxt5`]; the caller decides about the alpha and normal-map variants.
    pub format: Format,
    pub kind: Kind,
    pub width: u16,
    pub height: u16,
    pub mip_count: usize,
    /// Faces or slices.
    pub layer_count: usize,
    /// The file has a compression the game does not know: `data` are its
    /// pixels as `RGBA8`.
    pub recoded: bool,
    /// In the layout of `format`: the file's bytes, or converted ones.
    pub data: Cow<'a, [u8]>,
}

/// How the pixels of a file become those of a game format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stored {
    /// As they are.
    As,
    /// Pixels of `bytes` bytes; the byte of red, green, blue and alpha.
    Bytes {
        bytes: usize,
        at: [Option<usize>; 4],
    },
    /// Two-channel normal maps.
    Bc5,
    /// Blocks of a compression the game does not have.
    Unpack(Foreign),
}

/// Block compressions that are unpacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Foreign {
    Bc2,
    /// One channel, shown as grey.
    Bc4,
    Bc7,
}

impl Foreign {
    fn block_size(self) -> usize {
        match self {
            Self::Bc4 => 8,
            Self::Bc2 | Self::Bc7 => 16,
        }
    }

    /// The RGBA pixels of one block.
    fn unpack(self, block: &[u8]) -> [u8; 64] {
        let mut out = [0u8; 64];
        match self {
            Self::Bc2 => bcdec_rs::bc2(block, &mut out, 16),
            Self::Bc4 => {
                for (p, v) in out.chunks_exact_mut(4).zip(bc4(block)) {
                    p.copy_from_slice(&[v, v, v, 255]);
                }
            }
            Self::Bc7 => bcdec_rs::bc7(block, &mut out, 16),
        }
        out
    }
}

/// The format of a `DXGI_FORMAT` number (DX10 header).
fn dxgi_format(number: u32) -> Option<(Format, Stored)> {
    let bytes = |at: [Option<usize>; 4]| (Format::Rgba8, Stored::Bytes { bytes: 4, at });
    Some(match number {
        27..=29 => bytes([Some(0), Some(1), Some(2), Some(3)]),
        87 | 90 | 91 => (Format::Rgba8, Stored::As),
        88 | 92 | 93 => bytes([Some(2), Some(1), Some(0), None]),
        60 | 61 => (Format::L8, Stored::As),
        65 => (Format::A8, Stored::As),
        70..=72 => (Format::Dxt1c, Stored::As),
        76..=78 => (Format::Dxt5, Stored::As),
        82 | 83 => (Format::Dxt5Nm, Stored::Bc5),
        73..=75 => (Format::Rgba8, Stored::Unpack(Foreign::Bc2)),
        79 | 80 => (Format::Rgba8, Stored::Unpack(Foreign::Bc4)),
        97..=99 => (Format::Rgba8, Stored::Unpack(Foreign::Bc7)),
        _ => return None,
    })
}

/// 24 and 32-bit pixels with whole-byte channels.
fn byte_channels(bits: u32, masks: [u32; 4], alpha: bool) -> Option<Stored> {
    if !matches!(bits, 24 | 32) {
        return None;
    }
    let byte = |mask: u32| (0..bits as usize / 8).find(|&i| mask == 0xFF << (8 * i));
    let [r, g, b, a] = masks.map(byte);
    r.and(g).and(b)?;
    Some(Stored::Bytes {
        bytes: bits as usize / 8,
        at: [r, g, b, a.filter(|_| alpha)],
    })
}

/// One BC4 block: 16 values of a channel.
fn bc4(block: &[u8]) -> [u8; 16] {
    // The alpha half of a BC3 block has the same layout.
    let mut bc3 = [0u8; 16];
    bc3[..8].copy_from_slice(&block[..8]);
    let rgba = pixels::decode(&Format::Dxt5, 4, 4, &bc3).expect("one block");
    std::array::from_fn(|i| rgba[4 * i + 3])
}

/// Converts one surface; `data` holds exactly its bytes.
fn convert(stored: Stored, w: usize, h: usize, data: &[u8]) -> Result<Vec<u8>> {
    match stored {
        Stored::As => Ok(data.to_vec()),
        Stored::Bytes { bytes, at } => Ok(data
            .chunks_exact(bytes)
            .flat_map(|p| [at[2], at[1], at[0], at[3]].map(|i| i.map_or(255, |i| p[i])))
            .collect()),
        Stored::Bc5 => {
            let mut rgba = vec![255u8; w * h * 4];
            let across = w.div_ceil(4);
            for (i, block) in data.chunks_exact(16).enumerate() {
                let (x, y) = (bc4(block), bc4(&block[8..]));
                for t in 0..16 {
                    let (px, py) = (i % across * 4 + t % 4, i / across * 4 + t / 4);
                    if px < w && py < h {
                        rgba[(py * w + px) * 4..][..2].copy_from_slice(&[x[t], y[t]]);
                    }
                }
            }
            pixels::encode(&Format::Dxt5Nm, w, h, &rgba)
        }
        Stored::Unpack(kind) => {
            let mut rgba = vec![0u8; w * h * 4];
            let across = w.div_ceil(4);
            for (i, block) in data.chunks_exact(kind.block_size()).enumerate() {
                let unpacked = kind.unpack(block);
                for (t, p) in unpacked.chunks_exact(4).enumerate() {
                    let (px, py) = (i % across * 4 + t % 4, i / across * 4 + t / 4);
                    if px < w && py < h {
                        rgba[(py * w + px) * 4..][..4].copy_from_slice(p);
                    }
                }
            }
            pixels::encode(&Format::Rgba8, w, h, &rgba)
        }
    }
}

/// The largest level of a flat DDS texture as RGBA pixels.
pub fn rgba(file: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    let image = read(file)?;
    let (w, h) = (usize::from(image.width), usize::from(image.height));
    let side = pixels::MAX_PNG_SIDE;
    if u32::from(image.width.max(image.height)) > side {
        return Err(Error::InvalidArgument(format!(
            "DDS image of {w}x{h} pixels; at most {side}x{side} is supported"
        )));
    }
    let mut rgba = pixels::decode(&image.format, w, h, &image.data)?;
    if image.format == Format::Dxt5Nm {
        pixels::rebuild_normal_map(&mut rgba);
    }
    Ok((w, h, rgba))
}

/// Reads a DDS file written by [`write`] or by a common DDS tool.
pub fn read(file: &[u8]) -> Result<DdsImage<'_>> {
    let le = Endian::Little;
    if io::slice(file, 0, 4)? != MAGIC {
        return Err(Error::BadMagic {
            what: "DDS",
            found: io::read_u32(file, 0, le)?,
        });
    }
    let field = |index: usize| io::read_u32(file, 4 + 4 * index, le);
    if field(0)? != HEADER_SIZE {
        return Err(Error::malformed("DDS", 4, "unexpected header size"));
    }
    let flags = field(1)?;
    let height = field(2)?;
    let width = field(3)?;
    let depth = field(5)?;
    let mips = if flags & DDSD_MIPMAPCOUNT != 0 {
        field(6)?.max(1)
    } else {
        1
    };
    let pf_flags = field(19)?;
    let four_cc: [u8; 4] = io::slice(file, 84, 4)?.try_into().expect("four bytes");
    let bits = field(21)?;
    let masks = [field(22)?, field(23)?, field(24)?, field(25)?];
    let caps2 = field(27)?;
    let compressed = pf_flags & DDPF_FOURCC != 0;
    let mut prefix = PREFIX_SIZE;
    let (format, stored) = if compressed && &four_cc == b"DX10" {
        prefix += DX10_SIZE;
        let number = io::read_u32(file, PREFIX_SIZE, le)?;
        if io::read_u32(file, PREFIX_SIZE + 12, le)? > 1 {
            return Err(Error::InvalidArgument(
                "the DDS file is an array of textures; save one of them".into(),
            ));
        }
        dxgi_format(number).ok_or_else(|| {
            Error::InvalidArgument(format!(
                "unsupported DDS format (DXGI {number}); save the texture as BC1 (DXT1) or BC3 (DXT5)"
            ))
        })?
    } else if compressed {
        match &four_cc {
            b"DXT1" => (Format::Dxt1c, Stored::As),
            b"DXT5" => (Format::Dxt5, Stored::As),
            b"ATI2" | b"BC5U" => (Format::Dxt5Nm, Stored::Bc5),
            b"DXT3" => (Format::Rgba8, Stored::Unpack(Foreign::Bc2)),
            b"ATI1" | b"BC4U" => (Format::Rgba8, Stored::Unpack(Foreign::Bc4)),
            other => {
                return Err(Error::InvalidArgument(format!(
                    "unsupported DDS compression {}; save the texture as DXT1 or DXT5",
                    String::from_utf8_lossy(other)
                )));
            }
        }
    } else {
        let candidates = [Format::L8, Format::A8, Format::L8A8, Format::Rgba8];
        let same = candidates.into_iter().find(|f| {
            pixel_format(f).is_ok_and(|pf| {
                pf.bits == bits
                    && pf.masks == masks
                    && (pf.flags & !DDPF_ALPHAPIXELS) == (pf_flags & !DDPF_ALPHAPIXELS)
            })
        });
        match same {
            Some(format) => (format, Stored::As),
            None => byte_channels(bits, masks, pf_flags & DDPF_ALPHAPIXELS != 0)
                .filter(|_| pf_flags & DDPF_RGB != 0)
                .map(|stored| (Format::Rgba8, stored))
                .ok_or_else(|| {
                    Error::InvalidArgument(format!(
                        "unsupported uncompressed DDS layout: {bits} bit(s), masks {masks:08x?}; \
                         save the texture as DXT1, DXT5 or A8R8G8B8"
                    ))
                })?,
        }
    };

    let (kind, layer_count) = if caps2 & DDSCAPS2_CUBEMAP_ALL_FACES == DDSCAPS2_CUBEMAP_ALL_FACES {
        (Kind::Cube, 6)
    } else if caps2 & DDSCAPS2_VOLUME != 0 {
        (Kind::Volume, depth.max(1) as usize)
    } else {
        (Kind::Flat, 1)
    };
    if kind != Kind::Flat && mips > 1 {
        return Err(Error::InvalidArgument(
            "cube and volume textures must have a single mip level".into(),
        ));
    }
    let too_big = |v: u32| {
        u16::try_from(v).map_err(|_| Error::InvalidArgument(format!("texture size {v} too large")))
    };
    let (width, height) = (too_big(width)?, too_big(height)?);
    if width == 0 || height == 0 {
        return Err(Error::InvalidArgument(format!(
            "the DDS file has no picture: its size is {width}x{height}"
        )));
    }
    // A 16-bit size has at most 17 levels; below 1x1 a mip chain cannot go.
    let max_mips = u32::BITS - u32::from(width.max(height).max(1)).leading_zeros();
    if mips > max_mips {
        return Err(Error::InvalidArgument(format!(
            "{mips} mip levels for a {width}x{height} texture"
        )));
    }
    if layer_count > usize::from(u8::MAX) {
        return Err(Error::InvalidArgument(format!(
            "{layer_count} slices; a texture has at most 255"
        )));
    }

    let levels: Vec<(usize, usize, usize)> = (0..mips as usize)
        .map(|mip| {
            let w = (width as usize >> mip).max(1);
            let h = (height as usize >> mip).max(1);
            let size = match stored {
                Stored::Bytes { bytes, .. } => w * h * bytes,
                Stored::Unpack(kind) => w.div_ceil(4) * h.div_ceil(4) * kind.block_size(),
                _ => format.surface_size(w, h).expect("known format"),
            };
            (w, h, size)
        })
        .collect();
    let size = levels.iter().map(|l| l.2).sum::<usize>() * layer_count;
    let data = io::slice(file, prefix, size).map_err(|_| {
        Error::malformed("DDS", prefix, "pixel data shorter than the header implies")
    })?;
    let data = if stored == Stored::As {
        Cow::Borrowed(data)
    } else {
        let mut out = Vec::new();
        let mut rest = data;
        for &(w, h, size) in levels.iter().cycle().take(levels.len() * layer_count) {
            let (surface, next) = rest.split_at(size);
            out.extend(convert(stored, w, h, surface)?);
            rest = next;
        }
        Cow::Owned(out)
    };
    Ok(DdsImage {
        format,
        kind,
        width,
        height,
        mip_count: mips as usize,
        layer_count,
        recoded: matches!(stored, Stored::Unpack(_)),
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Found by the fuzzer: such a texture could not be decoded.
    #[test]
    fn a_file_without_a_size_is_refused() {
        let mut file = vec![0u8; PREFIX_SIZE + 64];
        file[..4].copy_from_slice(MAGIC);
        let put = |file: &mut [u8], at: usize, v: u32| {
            file[at..at + 4].copy_from_slice(&v.to_le_bytes());
        };
        put(&mut file, 4, HEADER_SIZE);
        put(&mut file, 80, DDPF_FOURCC);
        put(&mut file, 84, u32::from_le_bytes(*b"DXT1"));
        for (height, width, good) in [(0, 4, false), (4, 0, false), (4, 4, true)] {
            put(&mut file, 12, height);
            put(&mut file, 16, width);
            assert_eq!(read(&file).is_ok(), good, "{width}x{height}");
        }
    }
    use crate::resource::tg4::{PARAM_FORMAT, PARAM_MODE, ParamValue};

    fn header(
        format: &str,
        width: u16,
        height: u16,
        surfaces: u8,
        kind: Option<&str>,
    ) -> Tg4Header {
        let mut h = Tg4Header {
            version: 3,
            budget_hash: 0,
            package: "pkg".into(),
            name_hash: 1,
            name: "tex".into(),
            data_size: 0,
            width,
            height,
            padding: 0,
            surface_count: surfaces,
            params: Vec::new(),
        };
        h.set_param(PARAM_FORMAT, ParamValue::Str(format.into()));
        if let Some(kind) = kind {
            h.set_param(PARAM_MODE, ParamValue::Str(kind.into()));
        }
        h
    }

    fn roundtrip(h: &Tg4Header) -> (Vec<u8>, Vec<u8>) {
        let size = h.expected_data_size().unwrap();
        let data: Vec<u8> = (0..size).map(|i| (i * 7) as u8).collect();
        let file = write(h, &data).unwrap();
        assert_eq!(file.len(), PREFIX_SIZE + size);
        (file, data)
    }

    #[test]
    fn flat_compressed_texture() {
        let h = header("DXT5", 256, 64, 9, None);
        let (file, data) = roundtrip(&h);
        assert_eq!(&file[84..88], b"DXT5");
        let image = read(&file).unwrap();
        assert_eq!(image.format, Format::Dxt5);
        assert_eq!((image.width, image.height, image.mip_count), (256, 64, 9));
        assert_eq!(image.kind, Kind::Flat);
        assert_eq!(image.data, data);
    }

    #[test]
    fn cube_and_volume_textures() {
        let (file, data) = roundtrip(&header("DXT1c", 64, 64, 6, Some("cube")));
        let image = read(&file).unwrap();
        assert_eq!(
            (image.kind, image.layer_count, image.mip_count),
            (Kind::Cube, 6, 1)
        );
        assert_eq!(image.data, data);

        let (file, data) = roundtrip(&header("RGBA8", 32, 32, 32, Some("3d")));
        let image = read(&file).unwrap();
        assert_eq!(
            (image.kind, image.layer_count, image.format),
            (Kind::Volume, 32, Format::Rgba8)
        );
        assert_eq!(image.data, data);
    }

    #[test]
    fn uncompressed_formats_are_recognised() {
        for format in ["L8", "A8", "L8A8", "RGBA8"] {
            let (file, _) = roundtrip(&header(format, 16, 8, 5, None));
            assert_eq!(read(&file).unwrap().format.name(), format);
        }
    }

    #[test]
    fn rejects_bad_input() {
        let h = header("DXT1c", 16, 16, 1, None);
        assert!(write(&h, &[0; 3]).is_err(), "wrong data size");
        assert!(write(&header("XYZ", 4, 4, 1, None), &[]).is_err());
        let (file, _) = roundtrip(&h);
        assert!(read(&file[..100]).is_err());
        assert!(read(&file[..file.len() - 1]).is_err());
        assert!(read(b"PNG not a dds file at all, really").is_err());
        let mut dx10 = file.clone();
        dx10[84..88].copy_from_slice(b"DX10");
        assert!(read(&dx10).is_err());
    }

    /// Found by fuzzing: a huge mip or slice count made  loop for minutes
    /// or overflow the data size.
    #[test]
    fn rejects_implausible_mip_and_slice_counts() {
        let (file, _) = roundtrip(&header("DXT1c", 16, 16, 1, None));
        let mut mips = file.clone();
        let flags = u32::from_le_bytes(mips[8..12].try_into().unwrap()) | DDSD_MIPMAPCOUNT;
        mips[8..12].copy_from_slice(&flags.to_le_bytes());
        mips[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&mips).is_err());
        let mut slices = file;
        slices[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        slices[112..116].copy_from_slice(&DDSCAPS2_VOLUME.to_le_bytes());
        assert!(read(&slices).is_err());
    }

    /// A03-20: files of tools that no longer write the old header.
    #[test]
    fn reads_the_layouts_of_other_tools() {
        let flat = |four_cc: &[u8; 4], bits: u32, masks: [u32; 4], data: &[u8]| {
            let (mut file, _) = roundtrip(&header("DXT1c", 4, 4, 1, None));
            file.truncate(PREFIX_SIZE);
            let flags = if four_cc == &[0; 4] {
                DDPF_RGB
            } else {
                DDPF_FOURCC
            };
            file[80..84].copy_from_slice(&flags.to_le_bytes());
            file[84..88].copy_from_slice(four_cc);
            for (i, v) in [bits].into_iter().chain(masks).enumerate() {
                file[88 + 4 * i..92 + 4 * i].copy_from_slice(&v.to_le_bytes());
            }
            file.extend_from_slice(data);
            file
        };
        // X8R8G8B8 and R8G8B8: opaque.
        let masks = [0xFF_0000, 0xFF00, 0xFF, 0];
        let image = flat(&[0; 4], 32, masks, &[3, 2, 1, 0].repeat(16));
        let image = read(&image).unwrap();
        assert_eq!(
            (&image.format, &image.data[..4]),
            (&Format::Rgba8, &[3, 2, 1, 255][..])
        );
        let image = flat(&[0; 4], 24, masks, &[3, 2, 1].repeat(16));
        assert_eq!(rgba(&image).unwrap().2[..4], [1, 2, 3, 255]);
        // DX10: BC3 as it is, R8G8B8A8 with the channels in place.
        let dx10 = |number: u32, data: &[u8]| {
            let mut extra = Vec::new();
            for v in [number, 3, 0, 1, 0] {
                extra.extend_from_slice(&u32::to_le_bytes(v));
            }
            extra.extend_from_slice(data);
            flat(b"DX10", 0, [0; 4], &extra)
        };
        let block: Vec<u8> = (0..16).collect();
        let file = dx10(77, &block);
        let image = read(&file).unwrap();
        assert_eq!(
            (&image.format, &image.data[..]),
            (&Format::Dxt5, &block[..])
        );
        assert_eq!(
            rgba(&dx10(28, &[1, 2, 3, 4].repeat(16))).unwrap().2[..4],
            [1, 2, 3, 4]
        );
        // BC6H has colours no format of the game holds.
        let error = read(&dx10(95, &block)).unwrap_err().to_string();
        assert!(error.contains("BC1"), "{error}");
        // BC7, mode 6: one colour, both ends of the block the same.
        let mut bits = 1u128 << 6;
        for (i, v) in [0x60u128, 0x60, 0x20, 0x20, 0x10, 0x10, 0x7F, 0x7F]
            .into_iter()
            .enumerate()
        {
            bits |= v << (7 + 7 * i);
        }
        let file = dx10(98, &bits.to_le_bytes());
        let image = read(&file).unwrap();
        assert_eq!((&image.format, image.recoded), (&Format::Rgba8, true));
        assert_eq!(rgba(&file).unwrap().2[..4], [0xC0, 0x40, 0x20, 0xFE]);
        // BC2: four bits of alpha a pixel, and the colours of BC1.
        let mut bc2 = [0u8; 16];
        bc2[0] = 0x8F;
        bc2[8..12].copy_from_slice(&[0x00, 0xF8, 0x00, 0xF8]);
        let pixels = rgba(&flat(b"DXT3", 0, [0; 4], &bc2)).unwrap().2;
        assert_eq!(pixels[..12], [255, 0, 0, 255, 255, 0, 0, 136, 255, 0, 0, 0]);
        // BC4: a height or roughness map, grey.
        let pixels = rgba(&flat(b"ATI1", 0, [0; 4], &[77, 77, 0, 0, 0, 0, 0, 0]))
            .unwrap()
            .2;
        assert_eq!(pixels[..4], [77, 77, 77, 255]);
        // BC5: x 255, y 128.
        let mut normal = [0u8; 16];
        (normal[0], normal[8]) = (255, 128);
        let file = flat(b"ATI2", 0, [0; 4], &normal);
        assert_eq!(read(&file).unwrap().format, Format::Dxt5Nm);
        let pixel = &rgba(&file).unwrap().2[..4];
        assert!(pixel[0] > 250 && pixel[1].abs_diff(128) < 5, "{pixel:?}");
    }
}
