//! Pictures of other programs: PNG, JPEG, WebP, BMP, TGA and DDS files into
//! RGBA pixels, whatever the file is called.
//!
//! The size of a picture is checked against [`MAX_PNG_SIDE`] before its
//! pixels get memory: a few bytes of a damaged file must not ask for
//! gigabytes.

use super::pixels::{self, MAX_PNG_SIDE};
use super::tg4::Format;
use crate::{Error, Result};

/// Width, height and RGBA pixels, four bytes each, row by row from the top.
pub type Rgba = (usize, usize, Vec<u8>);

/// A picture format the toolkit reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureKind {
    Png,
    Jpeg,
    WebP,
    Bmp,
    Tga,
    Dds,
}

/// File extensions of the pictures [`decode`] reads.
pub const EXTENSIONS: [&str; 7] = ["png", "dds", "tga", "webp", "bmp", "jpg", "jpeg"];

impl PictureKind {
    /// The format of a file by its contents.
    pub fn of(file: &[u8]) -> Option<Self> {
        Some(if file.starts_with(b"\x89PNG") {
            Self::Png
        } else if file.starts_with(&[0xFF, 0xD8]) {
            Self::Jpeg
        } else if file.starts_with(b"DDS ") {
            Self::Dds
        } else if file.starts_with(b"RIFF") && file.get(8..12) == Some(b"WEBP") {
            Self::WebP
        } else if file.starts_with(b"BM") && Bmp::header(file).is_some() {
            Self::Bmp
        } else if Tga::header(file).is_some() {
            // TGA has no mark at its start: the last guess.
            Self::Tga
        } else {
            return None;
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::WebP => "WebP",
            Self::Bmp => "BMP",
            Self::Tga => "TGA",
            Self::Dds => "DDS",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
            Self::Bmp => "bmp",
            Self::Tga => "tga",
            Self::Dds => "dds",
        }
    }
}

/// What a texture is for: its format in the game and its colour space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// A colour without transparency: `DXT1c`.
    Color,
    /// A colour with holes: `DXT1a`, a pixel is there or not.
    Cutout,
    /// A colour with soft transparency (or a mask in its alpha): `DXT5`.
    Alpha,
    /// A normal map: `DXT5_NM`.
    Normal,
    /// Values, not colours (highlights, masks): `DXT1c`, linear.
    Mask,
}

impl Purpose {
    pub const ALL: [Self; 5] = [
        Self::Color,
        Self::Cutout,
        Self::Alpha,
        Self::Normal,
        Self::Mask,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Cutout => "cutout",
            Self::Alpha => "alpha",
            Self::Normal => "normal",
            Self::Mask => "mask",
        }
    }

    pub fn format(self) -> Format {
        match self {
            Self::Color | Self::Mask => Format::Dxt1c,
            Self::Cutout => Format::Dxt1a,
            Self::Alpha => Format::Dxt5,
            Self::Normal => Format::Dxt5Nm,
        }
    }

    /// Whether the game reads such a texture as sRGB (what nearly every
    /// texture of its materials with this use has in its header).
    pub fn srgb(self) -> bool {
        matches!(self, Self::Color | Self::Cutout | Self::Alpha)
    }
}

impl std::str::FromStr for Purpose {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "`{s}`: a texture is for color, cutout, alpha, normal or mask"
                ))
            })
    }
}

fn bad(kind: PictureKind, message: impl std::fmt::Display) -> Error {
    Error::InvalidArgument(format!(
        "{}: {message}; save the picture as PNG",
        kind.name()
    ))
}

/// Checks a size before its pixels are allocated.
fn sized(kind: PictureKind, width: u32, height: u32) -> Result<(usize, usize)> {
    if width == 0 || height == 0 {
        return Err(bad(kind, "a picture without pixels"));
    }
    if width.max(height) > MAX_PNG_SIDE {
        return Err(Error::InvalidArgument(format!(
            "{} of {width}x{height} pixels; at most {MAX_PNG_SIDE}x{MAX_PNG_SIDE} is supported, \
             make it smaller",
            kind.name()
        )));
    }
    Ok((width as usize, height as usize))
}

/// Decodes a picture file. Of a DDS file it is the largest level of a flat
/// texture; a two-channel normal map gets its third.
pub fn decode(file: &[u8]) -> Result<Rgba> {
    match PictureKind::of(file) {
        Some(PictureKind::Png) => pixels::decode_png(file),
        Some(PictureKind::Jpeg) => jpeg(file),
        Some(PictureKind::Dds) => super::dds::rgba(file),
        Some(PictureKind::WebP) => webp(file),
        Some(PictureKind::Bmp) => bmp(file),
        Some(PictureKind::Tga) => tga(file),
        None => Err(Error::InvalidArgument(
            "not a picture the toolkit reads; save it as PNG, DDS, TGA, WebP, BMP or JPEG".into(),
        )),
    }
}

fn jpeg(file: &[u8]) -> Result<Rgba> {
    use jpeg_decoder::PixelFormat;
    let bad = |m: &dyn std::fmt::Display| bad(PictureKind::Jpeg, m);
    let mut decoder = jpeg_decoder::Decoder::new(file);
    decoder.read_info().map_err(|e| bad(&e))?;
    let info = decoder.info().ok_or_else(|| bad(&"no header"))?;
    let (w, h) = sized(PictureKind::Jpeg, info.width.into(), info.height.into())?;
    let pixels = decoder.decode().map_err(|e| bad(&e))?;
    let rgba: Vec<u8> = match info.pixel_format {
        PixelFormat::RGB24 => pixels
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        PixelFormat::L8 => pixels.iter().flat_map(|&l| [l, l, l, 255]).collect(),
        PixelFormat::L16 => pixels
            .chunks_exact(2)
            .map(|p| (u16::from_ne_bytes([p[0], p[1]]) >> 8) as u8)
            .flat_map(|l| [l, l, l, 255])
            .collect(),
        // Inks, 255 for none: print pictures.
        PixelFormat::CMYK32 => pixels
            .chunks_exact(4)
            .flat_map(|p| {
                let mix = |c: u8| (u16::from(255 - c) * u16::from(255 - p[3]) / 255) as u8;
                [mix(p[0]), mix(p[1]), mix(p[2]), 255]
            })
            .collect(),
    };
    if rgba.len() != w * h * 4 {
        return Err(bad(&"the picture is cut short"));
    }
    Ok((w, h, rgba))
}

fn webp(file: &[u8]) -> Result<Rgba> {
    let bad = |m: &dyn std::fmt::Display| bad(PictureKind::WebP, m);
    let mut decoder =
        image_webp::WebPDecoder::new(std::io::Cursor::new(file)).map_err(|e| bad(&e))?;
    let (width, height) = decoder.dimensions();
    let (w, h) = sized(PictureKind::WebP, width, height)?;
    decoder.set_memory_limit(w * h * 16 + (1 << 20));
    let size = decoder
        .output_buffer_size()
        .ok_or_else(|| bad(&"too large"))?;
    let mut pixels = vec![0; size];
    decoder.read_image(&mut pixels).map_err(|e| bad(&e))?;
    if !decoder.has_alpha() {
        pixels = pixels
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
    }
    if pixels.len() != w * h * 4 {
        return Err(bad(&"the picture is cut short"));
    }
    Ok((w, h, pixels))
}

fn le16(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(
        d.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn le32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// The bits of `value` under `mask`, widened to eight.
fn masked(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let top = u64::from(mask >> shift);
    ((u64::from((value & mask) >> shift) * 255 + top / 2) / top) as u8
}

struct Bmp {
    width: u32,
    height: u32,
    /// Rows from the top down.
    down: bool,
    bits: u32,
    compression: u32,
    header: usize,
    pixels: usize,
    colours: usize,
}

impl Bmp {
    fn header(d: &[u8]) -> Option<Self> {
        let pixels = le32(d, 10)? as usize;
        let header = le32(d, 14)? as usize;
        if header == 12 {
            return Some(Self {
                width: le16(d, 18)?,
                height: le16(d, 20)?,
                down: false,
                bits: le16(d, 24)?,
                compression: 0,
                header,
                pixels,
                colours: 0,
            });
        }
        if !(40..=124).contains(&header) {
            return None;
        }
        let (width, height) = (le32(d, 18)? as i32, le32(d, 22)? as i32);
        Some(Self {
            width: u32::try_from(width).ok()?,
            height: height.unsigned_abs(),
            down: height < 0,
            bits: le16(d, 28)?,
            compression: le32(d, 30)?,
            header,
            pixels,
            colours: le32(d, 46)? as usize,
        })
    }
}

fn bmp(d: &[u8]) -> Result<Rgba> {
    let bad = |m: &str| bad(PictureKind::Bmp, m);
    let b = Bmp::header(d).ok_or_else(|| bad("a damaged header"))?;
    let (w, h) = sized(PictureKind::Bmp, b.width, b.height)?;
    if !matches!(b.compression, 0 | 3 | 6) {
        return Err(bad("a compressed BMP"));
    }
    let short = || bad("the picture is cut short");
    let stride = (w * b.bits as usize).div_ceil(32) * 4;
    let rows = d
        .get(b.pixels..)
        .filter(|p| p.len() >= stride * h)
        .ok_or_else(short)?;
    // Masks follow the 40-byte header, or are fields of a longer one.
    let masks = match (b.bits, b.compression) {
        (16 | 32, 3 | 6) => {
            let mask = |i: usize| le32(d, 14 + 40 + 4 * i).unwrap_or(0);
            let alpha = b.compression == 6 || b.header >= 56;
            [mask(0), mask(1), mask(2), if alpha { mask(3) } else { 0 }]
        }
        (16, _) => [0x7C00, 0x03E0, 0x001F, 0],
        _ => [0x00FF_0000, 0xFF00, 0xFF, 0],
    };
    let entry = if b.header == 12 { 3 } else { 4 };
    let palette = |i: usize| -> [u8; 4] {
        let at = 14 + b.header + if b.compression == 3 { 12 } else { 0 } + entry * i;
        let known = b.colours == 0 || i < b.colours;
        match d.get(at..at + 3).filter(|_| known && at + 3 <= b.pixels) {
            Some(c) => [c[2], c[1], c[0], 255],
            None => [0, 0, 0, 255],
        }
    };
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let from = if b.down { y } else { h - 1 - y };
        let row = &rows[from * stride..(from + 1) * stride];
        for x in 0..w {
            let pixel = match b.bits {
                1 | 4 | 8 => {
                    let bits = b.bits as usize;
                    let shift = 8 - bits - (x * bits) % 8;
                    palette((usize::from(row[x * bits / 8]) >> shift) & ((1 << bits) - 1))
                }
                16 | 32 => {
                    let v = if b.bits == 16 {
                        le16(row, x * 2)
                    } else {
                        le32(row, x * 4)
                    }
                    .ok_or_else(short)?;
                    let alpha = if masks[3] == 0 {
                        255
                    } else {
                        masked(v, masks[3])
                    };
                    [
                        masked(v, masks[0]),
                        masked(v, masks[1]),
                        masked(v, masks[2]),
                        alpha,
                    ]
                }
                24 => [row[x * 3 + 2], row[x * 3 + 1], row[x * 3], 255],
                _ => return Err(bad("an unusual number of bits a pixel")),
            };
            out[(y * w + x) * 4..][..4].copy_from_slice(&pixel);
        }
    }
    Ok((w, h, out))
}

struct Tga {
    /// 1 palette, 2 colours, 3 greys.
    kind: u8,
    packed: bool,
    width: u32,
    height: u32,
    bits: usize,
    descriptor: u8,
    palette_first: usize,
    palette_len: usize,
    palette_bits: usize,
    palette_at: usize,
}

impl Tga {
    fn header(d: &[u8]) -> Option<Self> {
        let h = d.get(..18)?;
        let (map, kind) = (h[1], h[2]);
        let bits = usize::from(h[16]);
        let palette_len = le16(h, 5)? as usize;
        let palette_bits = usize::from(h[7]);
        let fits = match kind & 0x7 {
            1 => map == 1 && matches!(bits, 8 | 16) && matches!(palette_bits, 15 | 16 | 24 | 32),
            2 => matches!(bits, 15 | 16 | 24 | 32),
            3 => matches!(bits, 8 | 16),
            _ => false,
        };
        // The two highest bits of the descriptor are zero in every file.
        if !fits || map > 1 || !matches!(kind, 1..=3 | 9..=11) || h[17] & 0xC0 != 0 {
            return None;
        }
        let (width, height) = (le16(h, 12)?, le16(h, 14)?);
        if width == 0 || height == 0 {
            return None;
        }
        Some(Self {
            kind: kind & 0x7,
            packed: kind & 0x8 != 0,
            width,
            height,
            bits,
            descriptor: h[17],
            palette_first: le16(h, 3)? as usize,
            palette_len: if map == 1 { palette_len } else { 0 },
            palette_bits,
            palette_at: 18 + usize::from(h[0]),
        })
    }
}

/// A colour of 15, 16, 24 or 32 bits, blue first; alpha as stored.
fn tga_colour(p: &[u8]) -> [u8; 4] {
    match *p {
        [a, b] => {
            let v = u32::from(u16::from_le_bytes([a, b]));
            let alpha = if v & 0x8000 != 0 { 255 } else { 0 };
            [masked(v, 0x7C00), masked(v, 0x03E0), masked(v, 0x1F), alpha]
        }
        [b, g, r] => [r, g, b, 255],
        [b, g, r, a] => [r, g, b, a],
        _ => [0, 0, 0, 255],
    }
}

fn tga(d: &[u8]) -> Result<Rgba> {
    let short = || bad(PictureKind::Tga, "the picture is cut short");
    let t = Tga::header(d).ok_or_else(|| bad(PictureKind::Tga, "a damaged header"))?;
    let (w, h) = sized(PictureKind::Tga, t.width, t.height)?;
    let entry = t.palette_bits.div_ceil(8);
    let palette_end = t.palette_at + t.palette_len * entry;
    let palette = d.get(t.palette_at..palette_end).ok_or_else(short)?;
    let size = t.bits.div_ceil(8);
    let mut rest = &d[palette_end..];
    let pixels = if t.packed {
        // Runs of one pixel and of different ones, each after a count.
        let mut out = Vec::new();
        while out.len() < w * h * size {
            let (&head, after) = rest.split_first().ok_or_else(short)?;
            let count = usize::from(head & 0x7F) + 1;
            let stored = if head & 0x80 != 0 { 1 } else { count };
            let run = after.get(..stored * size).ok_or_else(short)?;
            for _ in 0..count / stored {
                out.extend_from_slice(run);
            }
            rest = &after[stored * size..];
        }
        out.truncate(w * h * size);
        out
    } else {
        rest.get(..w * h * size).ok_or_else(short)?.to_vec()
    };
    let has_alpha = match t.kind {
        1 => t.palette_bits == 32,
        2 => t.bits == 32 || (t.bits == 16 && t.descriptor & 0xF != 0),
        _ => t.bits == 16,
    };
    let mut out = vec![0u8; w * h * 4];
    for (i, p) in pixels.chunks_exact(size).enumerate() {
        let mut colour = match t.kind {
            1 => {
                let index = usize::from(p[0]) | p.get(1).map_or(0, |&b| usize::from(b) << 8);
                index
                    .checked_sub(t.palette_first)
                    .and_then(|i| palette.get(i * entry..(i + 1) * entry))
                    .map_or([0, 0, 0, 255], tga_colour)
            }
            2 => tga_colour(p),
            _ => [p[0], p[0], p[0], p.get(1).copied().unwrap_or(255)],
        };
        if !has_alpha {
            colour[3] = 255;
        }
        let (x, y) = (i % w, i / w);
        let x = if t.descriptor & 0x10 != 0 {
            w - 1 - x
        } else {
            x
        };
        let y = if t.descriptor & 0x20 != 0 {
            y
        } else {
            h - 1 - y
        };
        out[(y * w + x) * 4..][..4].copy_from_slice(&colour);
    }
    // 32 bits with nothing in the last eight and none promised: no alpha.
    if t.descriptor & 0xF == 0 && out.chunks_exact(4).all(|p| p[3] == 0) {
        for p in out.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }
    Ok((w, h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2×2: red, green / blue, half-transparent white.
    const PIXELS: [[u8; 4]; 4] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 128],
    ];

    fn flat(alpha: bool) -> Vec<u8> {
        PIXELS
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], if alpha { p[3] } else { 255 }])
            .collect()
    }

    fn tga_file(kind: u8, bits: u8, descriptor: u8, body: &[u8]) -> Vec<u8> {
        let mut d = vec![0u8; 18];
        (d[2], d[12], d[14], d[16], d[17]) = (kind, 2, 2, bits, descriptor);
        d.extend_from_slice(body);
        d
    }

    fn bgra(order: [usize; 4], alpha: bool) -> Vec<u8> {
        order
            .iter()
            .flat_map(|&i| {
                let p = PIXELS[i];
                [p[2], p[1], p[0], p[3]]
                    .into_iter()
                    .take(if alpha { 4 } else { 3 })
            })
            .collect()
    }

    #[test]
    fn a_tga_reads_from_either_corner_packed_or_not() {
        let bottom_up = [2, 3, 0, 1];
        for (file, alpha) in [
            (tga_file(2, 32, 8, &bgra(bottom_up, true)), true),
            (tga_file(2, 32, 0x28, &bgra([0, 1, 2, 3], true)), true),
            (tga_file(2, 24, 0, &bgra(bottom_up, false)), false),
            (tga_file(2, 24, 0x30, &bgra([1, 0, 3, 2], false)), false),
        ] {
            assert_eq!(PictureKind::of(&file), Some(PictureKind::Tga));
            assert_eq!(decode(&file).unwrap(), (2, 2, flat(alpha)));
        }
        // A run of three pixels and one of its own.
        let packed = tga_file(10, 24, 0x20, &[0x82, 1, 2, 3, 0x00, 4, 5, 6]);
        let (_, _, rgba) = decode(&packed).unwrap();
        assert_eq!(rgba[..4], [3, 2, 1, 255]);
        assert_eq!(rgba[8..12], [3, 2, 1, 255]);
        assert_eq!(rgba[12..], [6, 5, 4, 255]);
        let grey = tga_file(3, 8, 0x20, &[0, 50, 100, 255]);
        assert_eq!(decode(&grey).unwrap().2[4..8], [50, 50, 50, 255]);
        // Alpha bytes nobody filled in.
        let empty = tga_file(2, 32, 0x20, &[9, 9, 9, 0].repeat(4));
        assert_eq!(decode(&empty).unwrap().2[..4], [9, 9, 9, 255]);
        for cut in [18, 20, packed.len() - 1] {
            assert!(decode(&packed[..cut]).is_err(), "{cut}");
        }
    }

    fn bmp_file(bits: u16, height: i32, extra: &[u8], rows: &[u8], compression: u32) -> Vec<u8> {
        let mut d = b"BM".to_vec();
        let at = 54 + extra.len() as u32;
        d.extend((at + rows.len() as u32).to_le_bytes());
        d.extend([0; 4]);
        d.extend(at.to_le_bytes());
        d.extend(40u32.to_le_bytes());
        d.extend(2i32.to_le_bytes());
        d.extend(height.to_le_bytes());
        d.extend(1u16.to_le_bytes());
        d.extend(bits.to_le_bytes());
        d.extend(compression.to_le_bytes());
        d.extend([0; 20]);
        d.extend_from_slice(extra);
        d.extend_from_slice(rows);
        d
    }

    #[test]
    fn a_bmp_reads_in_its_usual_layouts() {
        let row = |a: usize, b: usize| {
            let mut r = bgra([a, b, a, b], false)[..6].to_vec();
            r.extend([0; 2]);
            r
        };
        let up = bmp_file(24, 2, &[], &[row(2, 3), row(0, 1)].concat(), 0);
        let down = bmp_file(24, -2, &[], &[row(0, 1), row(2, 3)].concat(), 0);
        for file in [&up, &down] {
            assert_eq!(PictureKind::of(file), Some(PictureKind::Bmp));
            assert_eq!(decode(file).unwrap(), (2, 2, flat(false)));
        }
        // The fourth byte of plain 32-bit pixels means nothing.
        let wide = bmp_file(32, -2, &[], &bgra([0, 1, 2, 3], true), 0);
        assert_eq!(decode(&wide).unwrap().2, flat(false));
        let masks: Vec<u8> = [0x00FF_0000u32, 0xFF00, 0xFF, 0xFF00_0000]
            .iter()
            .flat_map(|m| m.to_le_bytes())
            .collect();
        let alpha = bmp_file(32, -2, &masks, &bgra([0, 1, 2, 3], true), 6);
        assert_eq!(decode(&alpha).unwrap().2, flat(true));
        let palette: Vec<u8> = PIXELS.iter().flat_map(|p| [p[2], p[1], p[0], 0]).collect();
        let indexed = bmp_file(4, -2, &palette, &[0x01, 0, 0, 0, 0x23, 0, 0, 0], 0);
        assert_eq!(decode(&indexed).unwrap().2, flat(false));
        let run_length = bmp_file(8, 2, &palette, &[0; 8], 1);
        let e = decode(&run_length).unwrap_err().to_string();
        assert!(e.contains("compressed") && e.contains("PNG"), "{e}");
        assert!(decode(&up[..up.len() - 4]).is_err());
    }

    #[test]
    fn a_webp_reads_and_a_damaged_one_is_an_error() {
        let mut file = Vec::new();
        image_webp::WebPEncoder::new(&mut file)
            .encode(&flat(true), 2, 2, image_webp::ColorType::Rgba8)
            .unwrap();
        assert_eq!(PictureKind::of(&file), Some(PictureKind::WebP));
        assert_eq!(decode(&file).unwrap(), (2, 2, flat(true)));
        let e = decode(&file[..file.len() / 2]).unwrap_err().to_string();
        assert!(e.contains("WebP") && e.contains("PNG"), "{e}");
    }

    #[test]
    fn sizes_are_checked_before_the_pixels() {
        let mut huge = tga_file(2, 32, 0, &[]);
        huge[12..16].copy_from_slice(&[0xFF; 4]);
        let e = decode(&huge).unwrap_err().to_string();
        assert!(e.contains("65535x65535"), "{e}");
        let mut huge = bmp_file(24, 2, &[], &[], 0);
        huge[18..22].copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
        assert!(decode(&huge).is_err());
        assert!(decode(b"not a picture at all, only text").is_err());
        assert!(decode(b"").is_err());
    }
}
