//! Pictures of a video, one after another, and what is done to them before
//! they are encoded: a part of the video, another frame rate, the size of the
//! game's movies.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::frames::MovieFrames;
use super::input::Y4mReader;
use super::vp6::Picture;
use crate::resource::picture;
use crate::{Error, Result};

/// Longest side of a picture the encoder takes.
pub const MAX_SIDE: usize = 4080;

/// Frames in the order they are shown.
pub trait FrameSource {
    /// Width and height, both even.
    fn size(&self) -> (usize, usize);
    /// Frames per second as a fraction, when the source says it.
    fn rate(&self) -> Option<(u32, u32)>;
    /// The next frame, or `None` after the last one.
    fn next(&mut self) -> Result<Option<Picture>>;
    /// Passes over frames that are not needed.
    fn skip(&mut self, frames: usize) -> Result<()> {
        for _ in 0..frames {
            if self.next()?.is_none() {
                break;
            }
        }
        Ok(())
    }
}

impl<R: Read> FrameSource for Y4mReader<R> {
    fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    fn rate(&self) -> Option<(u32, u32)> {
        self.rate
    }

    fn next(&mut self) -> Result<Option<Picture>> {
        self.next_frame()
    }
}

/// A movie of the game, decoded.
pub struct MovieSource<D: AsRef<[u8]>> {
    frames: MovieFrames<D>,
    at: usize,
    /// The frames were stored top-down (Flash).
    upside_down: bool,
}

impl<D: AsRef<[u8]>> MovieSource<D> {
    pub fn new(data: D, upside_down: bool) -> Result<Self> {
        Ok(Self {
            frames: MovieFrames::new(data)?,
            at: 0,
            upside_down,
        })
    }
}

impl<D: AsRef<[u8]>> FrameSource for MovieSource<D> {
    fn size(&self) -> (usize, usize) {
        let h = self.frames.header();
        (usize::from(h.width) & !1, usize::from(h.height) & !1)
    }

    fn rate(&self) -> Option<(u32, u32)> {
        let h = self.frames.header();
        (h.rate_num > 0 && h.rate_den > 0).then_some((h.rate_num, h.rate_den))
    }

    fn next(&mut self) -> Result<Option<Picture>> {
        if self.at >= self.frames.len() {
            return Ok(None);
        }
        let picture = self.frames.display(self.at)?;
        self.at += 1;
        Ok(Some(if self.upside_down {
            picture.flipped()
        } else {
            picture
        }))
    }

    fn skip(&mut self, frames: usize) -> Result<()> {
        self.at += frames;
        Ok(())
    }
}

fn le32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
}

fn le16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes(b.try_into().expect("2 bytes")))
}

/// How the frames of an AVI file are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AviCodec {
    Jpeg,
    /// Bytes of a pixel: blue, green, red and a spare one.
    Bgr(usize),
    /// Y, U, Y, V.
    Yuy2,
    /// U, Y, V, Y.
    Uyvy,
    /// Planes; V before U when set.
    Yuv420 {
        v_first: bool,
    },
    Vp6,
}

/// An AVI file: Motion JPEG or no compression, sound as a WAVE file has it.
/// Frames are read from the file one by one.
#[derive(Debug)]
pub struct AviFile {
    file: File,
    path: PathBuf,
    codec: Option<AviCodec>,
    fourcc: String,
    width: usize,
    height: usize,
    top_down: bool,
    rate: Option<(u32, u32)>,
    frames: Vec<(u64, u32)>,
    at: usize,
    last: Option<Picture>,
    /// `WAVEFORMATEX` and the pieces of the sound.
    sound: Option<Vec<u8>>,
    pieces: Vec<(u64, u32)>,
}

impl AviFile {
    /// Reads the structure of the file.
    pub fn open(path: &Path) -> Result<Self> {
        let io = |e| Error::io(path, e);
        let file = File::open(path).map_err(io)?;
        let len = file.metadata().map_err(io)?.len();
        let mut out = Self {
            file,
            path: path.to_owned(),
            codec: None,
            fourcc: String::new(),
            width: 0,
            height: 0,
            top_down: false,
            rate: None,
            frames: Vec::new(),
            at: 0,
            last: None,
            sound: None,
            pieces: Vec::new(),
        };
        let head = out.bytes(0, 12)?;
        if head.get(..4) != Some(b"RIFF") || head.get(8..12) != Some(b"AVI ") {
            return Err(Error::malformed("AVI", 0, "not an AVI file"));
        }
        let mut streams: Vec<[u8; 4]> = Vec::new();
        let (mut video, mut audio) = (None, None);
        // Lists are opened by going on inside them; every list and every
        // chunk is passed once.
        let mut at = 0u64;
        while at + 8 <= len {
            let chunk = out.bytes(at, 12)?;
            let size = u64::from(le32(&chunk, 4));
            let body = at + 8;
            let id: [u8; 4] = chunk[..4].try_into().expect("4 bytes");
            if &id == b"RIFF" || (&id == b"LIST" && chunk.get(8..12) != Some(b"INFO")) {
                at = body + 4;
                continue;
            }
            let end = (body + size).min(len);
            let number = std::str::from_utf8(&id[..2])
                .ok()
                .and_then(|n| n.parse::<usize>().ok());
            match &id {
                b"strh" => {
                    let head = out.bytes(body, 48.min(size as usize))?;
                    let kind: [u8; 4] = head.get(..4).unwrap_or(b"????").try_into().expect("4");
                    if &kind == b"vids" && video.is_none() {
                        video = Some(streams.len());
                        let (scale, rate) = (le32(&head, 20), le32(&head, 24));
                        out.rate = (scale > 0 && rate > 0).then_some((rate, scale));
                    } else if &kind == b"auds" && audio.is_none() {
                        audio = Some(streams.len());
                    }
                    streams.push(kind);
                }
                b"strf" if !streams.is_empty() => {
                    let format = out.bytes(body, (size as usize).min(1 << 16))?;
                    if video == Some(streams.len() - 1) {
                        out.picture_format(&format);
                    } else if audio == Some(streams.len() - 1) {
                        out.sound = Some(format);
                    }
                }
                _ if number.is_some() && (&id[2..] == b"dc" || &id[2..] == b"db") => {
                    if number == video {
                        out.frames.push((body, (end - body) as u32));
                    }
                }
                _ if number.is_some() && &id[2..] == b"wb" && number == audio => {
                    out.pieces.push((body, (end - body) as u32));
                }
                _ => {}
            }
            at = body + size + (size & 1);
        }
        Ok(out)
    }

    fn bytes(&mut self, at: u64, size: usize) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let read = |file: &mut File, out: &mut Vec<u8>| {
            file.seek(SeekFrom::Start(at))?;
            file.take(size as u64).read_to_end(out)
        };
        read(&mut self.file, &mut out).map_err(|e| Error::io(&self.path, e))?;
        Ok(out)
    }

    fn picture_format(&mut self, format: &[u8]) {
        let height = le32(format, 8) as i32;
        self.width = le32(format, 4) as usize;
        self.height = height.unsigned_abs() as usize;
        self.top_down = height < 0;
        let bits = le16(format, 14);
        let four: [u8; 4] = le32(format, 16).to_le_bytes();
        self.fourcc = if four == [0; 4] {
            format!("RGB, {bits} bits")
        } else {
            String::from_utf8_lossy(&four).into_owned()
        };
        self.codec = match &four.map(|c| c.to_ascii_uppercase()) {
            b"MJPG" | b"JPEG" | b"AVRN" | b"DMB1" => Some(AviCodec::Jpeg),
            [0, 0, 0, 0] if bits == 24 => Some(AviCodec::Bgr(3)),
            [0, 0, 0, 0] if bits == 32 => Some(AviCodec::Bgr(4)),
            b"YUY2" | b"YUYV" => Some(AviCodec::Yuy2),
            b"UYVY" | b"2VUY" => Some(AviCodec::Uyvy),
            b"I420" | b"IYUV" => Some(AviCodec::Yuv420 { v_first: false }),
            b"YV12" => Some(AviCodec::Yuv420 { v_first: true }),
            b"VP60" | b"VP61" | b"VP62" => Some(AviCodec::Vp6),
            _ => None,
        };
    }

    /// Whether [`FrameSource`] can read its pictures; `Err` names the codec.
    pub fn readable(&self) -> std::result::Result<(), String> {
        let size = 2..=MAX_SIDE;
        if !size.contains(&self.width) || !size.contains(&self.height) {
            return Err(format!("a picture of {}x{}", self.width, self.height));
        }
        match self.codec {
            Some(AviCodec::Vp6) | None => Err(format!("AVI video codec {}", self.fourcc)),
            _ if self.frames.is_empty() => Err("an AVI file without pictures".into()),
            _ => Ok(()),
        }
    }

    pub fn is_vp6(&self) -> bool {
        self.codec == Some(AviCodec::Vp6)
    }

    /// The sound as a WAVE file; `None` without one.
    pub fn sound(&mut self) -> Result<Option<Vec<u8>>> {
        let Some(format) = self.sound.clone().filter(|_| !self.pieces.is_empty()) else {
            return Ok(None);
        };
        let total: u64 = self.pieces.iter().map(|p| u64::from(p.1)).sum();
        // MP3 needs no container.
        let raw = le16(&format, 0) == 0x55;
        let mut out = Vec::new();
        if !raw {
            let size = 20 + format.len() as u64 + total;
            let u32_of = |v: u64| u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes();
            out.extend_from_slice(b"RIFF");
            out.extend_from_slice(&u32_of(size));
            out.extend_from_slice(b"WAVEfmt ");
            out.extend_from_slice(&u32_of(format.len() as u64));
            out.extend_from_slice(&format);
            if format.len() % 2 == 1 {
                out.push(0);
            }
            out.extend_from_slice(b"data");
            out.extend_from_slice(&u32_of(total));
        }
        for (at, size) in self.pieces.clone() {
            out.extend(self.bytes(at, size as usize)?);
        }
        Ok(Some(out))
    }

    fn picture(&self, data: &[u8]) -> Result<Picture> {
        let short = || Error::malformed("AVI", 0, "a picture is cut short");
        let (w, h) = (self.width, self.height);
        let codec = self.codec.expect("checked by readable");
        if codec == AviCodec::Jpeg {
            let (w, h, rgba) = picture::decode(data)?;
            return Ok(from_rgba(w, h, &rgba));
        }
        if let AviCodec::Bgr(bytes) = codec {
            let stride = (w * bytes).next_multiple_of(4);
            let data = data.get(..stride * h).ok_or_else(short)?;
            let mut rgba = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                let y = if self.top_down { y } else { h - 1 - y };
                for p in data[y * stride..][..w * bytes].chunks_exact(bytes) {
                    rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
                }
            }
            return Ok(from_rgba(w, h, &rgba));
        }
        let (pw, ph) = (w & !1, h & !1);
        let mut out = Picture::new(pw, ph);
        if let AviCodec::Yuv420 { v_first } = codec {
            let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
            let data = data.get(..w * h + 2 * cw * ch).ok_or_else(short)?;
            let mut copy = |plane: usize, from: usize, stride: usize| {
                let to = out.stride(plane);
                for (y, row) in out.planes[plane].chunks_exact_mut(to).enumerate() {
                    row.copy_from_slice(&data[from + y * stride..][..to]);
                }
            };
            let (first, second) = (w * h, w * h + cw * ch);
            copy(0, 0, w);
            copy(1, if v_first { second } else { first }, cw);
            copy(2, if v_first { first } else { second }, cw);
            return Ok(out);
        }
        // Two pixels in four bytes; the colour of two rows is averaged.
        let luma = usize::from(codec == AviCodec::Uyvy);
        let stride = (w * 2).next_multiple_of(4);
        let data = data.get(..stride * h).ok_or_else(short)?;
        for y in 0..ph {
            for x in 0..pw {
                out.planes[0][y * pw + x] = data[y * stride + x * 2 + luma];
            }
        }
        for y in 0..ph / 2 {
            for x in 0..pw / 2 {
                for (plane, at) in [(1, 1 - luma), (2, 3 - luma)] {
                    let pair = |row: usize| u16::from(data[row * stride + x * 4 + at]);
                    let mean = (pair(2 * y) + pair(2 * y + 1)).div_ceil(2);
                    out.planes[plane][y * pw / 2 + x] = mean as u8;
                }
            }
        }
        Ok(out)
    }
}

impl FrameSource for AviFile {
    fn size(&self) -> (usize, usize) {
        (self.width & !1, self.height & !1)
    }

    fn rate(&self) -> Option<(u32, u32)> {
        self.rate
    }

    fn next(&mut self) -> Result<Option<Picture>> {
        let Some(&(at, size)) = self.frames.get(self.at) else {
            return Ok(None);
        };
        self.at += 1;
        // An empty frame repeats the one before.
        if size == 0
            && let Some(last) = &self.last
        {
            return Ok(Some(last.clone()));
        }
        let data = self.bytes(at, size as usize)?;
        let picture = match self.picture(&data) {
            Ok(p) if (p.width, p.height) == self.size() => p,
            Ok(p) => {
                return Err(Error::malformed(
                    "AVI",
                    at as usize,
                    format!("a picture of {}x{}", p.width, p.height),
                ));
            }
            Err(e) => {
                return Err(Error::InvalidArgument(format!(
                    "frame {} of {}: {e}",
                    self.at - 1,
                    self.path.display()
                )));
            }
        };
        self.last = Some(picture.clone());
        Ok(Some(picture))
    }

    fn skip(&mut self, frames: usize) -> Result<()> {
        self.at += frames;
        Ok(())
    }
}

/// Pictures of a folder in the order of their names (`0001.png`, …).
pub struct ImageFolder {
    files: Vec<PathBuf>,
    size: (usize, usize),
    at: usize,
}

impl ImageFolder {
    pub fn open(folder: &Path) -> Result<Self> {
        let io = |e| Error::io(folder, e);
        let mut files = Vec::new();
        for entry in std::fs::read_dir(folder).map_err(io)? {
            let path = entry.map_err(io)?.path();
            let known = path.extension().is_some_and(|e| {
                ["png", "jpg", "jpeg", "bmp", "tga", "webp"]
                    .iter()
                    .any(|k| e.eq_ignore_ascii_case(k))
            });
            if known {
                files.push(path);
            }
        }
        files.sort_by_key(|p| natural(&p.file_name().unwrap_or_default().to_string_lossy()));
        let first = files.first().ok_or_else(|| {
            Error::InvalidArgument(format!(
                "{} has no pictures (PNG, JPEG, BMP, TGA, WebP)",
                folder.display()
            ))
        })?;
        let picture = read_picture(first)?;
        Ok(Self {
            size: (picture.width, picture.height),
            files,
            at: 0,
        })
    }
}

/// A name with its numbers as numbers: `9.png` comes before `10.png`.
fn natural(name: &str) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let text = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        let (word, tail) = rest.split_at(text);
        let digits = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        let (number, tail) = tail.split_at(digits);
        out.push((0, word.to_lowercase()));
        out.push((number.parse().unwrap_or(u64::MAX), String::new()));
        rest = tail;
    }
    out
}

fn read_picture(path: &Path) -> Result<Picture> {
    let data = std::fs::read(path).map_err(|e| Error::io(path, e))?;
    let (w, h, rgba) = picture::decode(&data)
        .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))?;
    if w < 2 || h < 2 {
        return Err(Error::InvalidArgument(format!(
            "{}: a picture of {w}x{h}",
            path.display()
        )));
    }
    Ok(from_rgba(w, h, &rgba))
}

impl FrameSource for ImageFolder {
    fn size(&self) -> (usize, usize) {
        self.size
    }

    fn rate(&self) -> Option<(u32, u32)> {
        None
    }

    fn next(&mut self) -> Result<Option<Picture>> {
        let Some(path) = self.files.get(self.at) else {
            return Ok(None);
        };
        self.at += 1;
        let picture = read_picture(path)?;
        if (picture.width, picture.height) != self.size {
            return Err(Error::InvalidArgument(format!(
                "{} is {}x{}, the first picture of the folder is {}x{}",
                path.display(),
                picture.width,
                picture.height,
                self.size.0,
                self.size.1
            )));
        }
        Ok(Some(picture))
    }

    fn skip(&mut self, frames: usize) -> Result<()> {
        self.at += frames;
        Ok(())
    }
}

/// RGBA pixels as 4:2:0 (BT.601, 16 to 235, as the game's player expects);
/// an odd last row or column is left out.
pub fn from_rgba(width: usize, height: usize, rgba: &[u8]) -> Picture {
    let (w, h) = (width & !1, height & !1);
    let mut out = Picture::new(w, h);
    let [luma, u, v] = &mut out.planes;
    luma.par_chunks_exact_mut(w * 2)
        .zip(
            u.par_chunks_exact_mut(w / 2)
                .zip(v.par_chunks_exact_mut(w / 2)),
        )
        .enumerate()
        .for_each(|(pair, (luma, (u, v)))| {
            let mut sums = vec![[0i32; 3]; w / 2];
            for (k, row) in luma.chunks_exact_mut(w).enumerate() {
                let pixels = &rgba[(pair * 2 + k) * width * 4..][..w * 4];
                for (x, (out, p)) in row.iter_mut().zip(pixels.chunks_exact(4)).enumerate() {
                    let [r, g, b] = [p[0], p[1], p[2]].map(i32::from);
                    *out = ((16829 * r + 33039 * g + 6416 * b + 32768) >> 16) as u8 + 16;
                    for (sum, c) in sums[x / 2].iter_mut().zip([r, g, b]) {
                        *sum += c;
                    }
                }
            }
            for (x, [r, g, b]) in sums.into_iter().enumerate() {
                let round = 1 << 17;
                u[x] = (((-9714 * r - 19071 * g + 28784 * b + round) >> 18) + 128) as u8;
                v[x] = (((28784 * r - 24103 * g - 4681 * b + round) >> 18) + 128) as u8;
            }
        });
    out
}

/// What to do with a picture of another shape than the game's movies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// The whole picture, black bars on two sides.
    #[default]
    Bars,
    /// Fill the frame; what sticks out is cut.
    Fill,
    /// Fill the frame by changing the proportions.
    Stretch,
    /// Leave the size of the video.
    Keep,
}

impl std::str::FromStr for Fit {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, String> {
        Ok(match s.trim().to_ascii_lowercase().as_str() {
            "bars" => Self::Bars,
            "fill" => Self::Fill,
            "stretch" => Self::Stretch,
            "keep" => Self::Keep,
            _ => return Err(format!("`{s}`: give bars, fill, stretch or keep")),
        })
    }
}

/// The part of a source row or column a target sample is made of.
struct Weights {
    first: usize,
    weights: Vec<f32>,
}

/// Weights that bring `span` of a line (from, length) to `to` samples: a
/// triangle as wide as the step, so a smaller picture does not shimmer.
fn weights(from: f32, length: f32, to: usize, limit: usize) -> Vec<Weights> {
    let step = length / to as f32;
    let radius = step.max(1.0);
    (0..to)
        .map(|i| {
            let centre = from + (i as f32 + 0.5) * step - 0.5;
            let first = (centre - radius).ceil().max(0.0) as usize;
            let last = ((centre + radius).floor().max(0.0) as usize).min(limit - 1);
            let first = first.min(last);
            let mut weights: Vec<f32> = (first..=last)
                .map(|k| (1.0 - (k as f32 - centre).abs() / radius).max(0.0))
                .collect();
            let sum: f32 = weights.iter().sum();
            if sum > 0.0 {
                weights.iter_mut().for_each(|w| *w /= sum);
            } else {
                weights = vec![1.0 / (last - first + 1) as f32; last - first + 1];
            }
            Weights { first, weights }
        })
        .collect()
}

/// The rectangle `(x, y, width, height)` of the source and of the target.
type Rect = (usize, usize, usize, usize);

/// Pictures brought to one size.
struct Scaler {
    to: Rect,
    source: (usize, usize),
    target: (usize, usize),
    /// Columns and rows of the luma and of the colour planes.
    maps: [(Vec<Weights>, Vec<Weights>); 2],
}

impl Scaler {
    /// `None` when nothing is to be done.
    fn new(source: (usize, usize), target: (usize, usize), fit: Fit) -> Option<Self> {
        if source == target || fit == Fit::Keep {
            return None;
        }
        let whole = |s: (usize, usize)| (0, 0, s.0, s.1);
        let (mut from, mut to) = (whole(source), whole(target));
        let even = |v: f64, max: usize| (((v / 2.0).round() as usize) * 2).clamp(2, max);
        let ratio = |s: (usize, usize)| s.0 as f64 / s.1 as f64;
        let wider = ratio(source) > ratio(target);
        match fit {
            Fit::Bars if wider => to.3 = even(target.0 as f64 / ratio(source), target.1),
            Fit::Bars => to.2 = even(target.1 as f64 * ratio(source), target.0),
            Fit::Fill if wider => from.2 = even(source.1 as f64 * ratio(target), source.0),
            Fit::Fill => from.3 = even(source.0 as f64 / ratio(target), source.1),
            Fit::Stretch | Fit::Keep => {}
        }
        let centre = |inner: usize, outer: usize| (outer - inner) / 4 * 2;
        to.0 = centre(to.2, target.0);
        to.1 = centre(to.3, target.1);
        from.0 = centre(from.2, source.0);
        from.1 = centre(from.3, source.1);
        let map = |half: usize| {
            let line = |at: usize, length: usize, to: usize, limit: usize| {
                weights(
                    (at / half) as f32,
                    (length / half) as f32,
                    to / half,
                    limit / half,
                )
            };
            (
                line(from.0, from.2, to.2, source.0),
                line(from.1, from.3, to.3, source.1),
            )
        };
        Some(Self {
            to,
            source,
            target,
            maps: [map(1), map(2)],
        })
    }

    fn scale(&self, picture: &Picture) -> Picture {
        debug_assert_eq!((picture.width, picture.height), self.source);
        let mut out = Picture::new(self.target.0, self.target.1);
        for (plane, target) in out.planes.iter_mut().enumerate() {
            let half = if plane == 0 { 1 } else { 2 };
            let (columns, rows) = &self.maps[half - 1];
            let stride = picture.stride(plane);
            let source = &picture.planes[plane];
            // Rows first: only those the target needs.
            let first = rows.first().map_or(0, |r| r.first);
            let last = rows.last().map_or(0, |r| r.first + r.weights.len());
            let width = columns.len();
            let mut lines = vec![0f32; width * (last - first)];
            lines
                .par_chunks_exact_mut(width)
                .enumerate()
                .for_each(|(y, line)| {
                    let row = &source[(first + y) * stride..][..stride];
                    for (out, c) in line.iter_mut().zip(columns) {
                        *out = (row[c.first..].iter().zip(&c.weights))
                            .map(|(&s, w)| f32::from(s) * w)
                            .sum();
                    }
                });
            let to_stride = self.target.0 / half;
            let (x, y) = (self.to.0 / half, self.to.1 / half);
            target[y * to_stride..][..rows.len() * to_stride]
                .par_chunks_exact_mut(to_stride)
                .zip(rows)
                .for_each(|(out, row)| {
                    let mut sum = vec![0f32; width];
                    for (k, w) in row.weights.iter().enumerate() {
                        let line = &lines[(row.first + k - first) * width..][..width];
                        for (s, l) in sum.iter_mut().zip(line) {
                            *s += l * w;
                        }
                    }
                    for (out, s) in out[x..x + width].iter_mut().zip(sum) {
                        *out = (s + 0.5) as u8;
                    }
                });
        }
        out
    }
}

/// What to take of a video.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Shape {
    /// Seconds of the source.
    pub start: f64,
    pub end: Option<f64>,
    /// The frame rate of the result: frames are left out or repeated, the
    /// speed stays.
    pub rate: Option<(u32, u32)>,
    pub size: Option<(usize, usize)>,
    pub fit: Fit,
}

/// A source with its [`Shape`].
pub struct Shaped<'a> {
    source: &'a mut dyn FrameSource,
    scaler: Option<Scaler>,
    size: (usize, usize),
    rate: Option<(u32, u32)>,
    /// Frames of the source per frame of the result, as a fraction.
    step: (u64, u64),
    /// Frames of the source that are left.
    left: usize,
    /// Frames of the source taken and of the result given.
    taken: u64,
    given: u64,
    held: Option<Picture>,
}

impl<'a> Shaped<'a> {
    pub fn new(source: &'a mut dyn FrameSource, shape: &Shape) -> Result<Self> {
        let own = source.rate().unwrap_or(super::container::NTSC_RATE);
        let fps = f64::from(own.0) / f64::from(own.1.max(1));
        let frame = |seconds: f64| (seconds * fps).round().max(0.0) as usize;
        let first = frame(shape.start);
        let left = match shape.end {
            Some(end) if frame(end) <= first => {
                return Err(Error::InvalidArgument(
                    "the end of the part comes before its start".into(),
                ));
            }
            Some(end) => frame(end) - first,
            None => usize::MAX,
        };
        source.skip(first)?;
        let size = source.size();
        let scaler = shape.size.and_then(|to| Scaler::new(size, to, shape.fit));
        let step = shape.rate.map_or((1, 1), |to| {
            (
                u64::from(own.0) * u64::from(to.1),
                u64::from(own.1) * u64::from(to.0),
            )
        });
        Ok(Self {
            size: scaler.as_ref().map_or(size, |s| s.target),
            rate: shape.rate.or(source.rate()),
            source,
            scaler,
            step,
            left,
            taken: 0,
            given: 0,
            held: None,
        })
    }
}

impl FrameSource for Shaped<'_> {
    fn size(&self) -> (usize, usize) {
        self.size
    }

    fn rate(&self) -> Option<(u32, u32)> {
        self.rate
    }

    fn next(&mut self) -> Result<Option<Picture>> {
        // The frame of the source that is shown at the time of this one.
        let wanted = u128::from(self.given) * u128::from(self.step.0) / u128::from(self.step.1);
        if wanted >= self.left as u128 {
            return Ok(None);
        }
        while u128::from(self.taken) <= wanted {
            let ahead = wanted as u64 - self.taken;
            if ahead > 0 {
                self.source.skip(ahead as usize)?;
                self.taken += ahead;
            }
            let Some(picture) = self.source.next()? else {
                return Ok(None);
            };
            self.taken += 1;
            self.held = Some(match &self.scaler {
                Some(s) => s.scale(&picture),
                None => picture,
            });
        }
        self.given += 1;
        Ok(self.held.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames of one brightness each.
    struct Plain {
        size: (usize, usize),
        count: usize,
        at: usize,
    }

    impl FrameSource for Plain {
        fn size(&self) -> (usize, usize) {
            self.size
        }

        fn rate(&self) -> Option<(u32, u32)> {
            Some((30, 1))
        }

        fn next(&mut self) -> Result<Option<Picture>> {
            if self.at >= self.count {
                return Ok(None);
            }
            let mut p = Picture::new(self.size.0, self.size.1);
            p.planes[0].fill(50 + self.at as u8);
            self.at += 1;
            Ok(Some(p))
        }
    }

    fn run(shape: &Shape, size: (usize, usize), count: usize) -> Vec<Picture> {
        let mut plain = Plain { size, count, at: 0 };
        let mut shaped = Shaped::new(&mut plain, shape).unwrap();
        std::iter::from_fn(|| shaped.next().unwrap()).collect()
    }

    fn middle(p: &Picture) -> u8 {
        p.planes[0][p.planes[0].len() / 2 + p.width / 2]
    }

    #[test]
    fn a_part_at_another_rate_keeps_its_speed() {
        let shape = Shape {
            start: 1.0,
            end: Some(3.0),
            rate: Some((15, 1)),
            ..Shape::default()
        };
        let out = run(&shape, (16, 16), 100);
        assert_eq!(out.len(), 30);
        assert_eq!((middle(&out[0]), middle(&out[29])), (80, 138));
        let twice = Shape {
            rate: Some((60, 1)),
            ..Shape::default()
        };
        let out = run(&twice, (16, 16), 10);
        assert_eq!(out.len(), 20);
        assert_eq!((middle(&out[2]), middle(&out[3])), (51, 51));
    }

    #[test]
    fn a_picture_of_another_shape_is_fitted() {
        let fitted = |fit| {
            let shape = Shape {
                size: Some((128, 72)),
                fit,
                ..Shape::default()
            };
            run(&shape, (64, 48), 1).remove(0)
        };
        let bars = fitted(Fit::Bars);
        assert_eq!((bars.width, bars.height), (128, 72));
        // 4:3 in 16:9: 96 columns with 16 black ones on each side.
        let row = &bars.planes[0][36 * 128..37 * 128];
        assert_eq!((row[15], row[16], row[111], row[112]), (16, 50, 50, 16));
        for fit in [Fit::Fill, Fit::Stretch] {
            assert!(fitted(fit).planes[0].iter().all(|&v| v == 50));
        }
        assert_eq!(fitted(Fit::Keep).width, 64);
    }

    #[test]
    fn colours_match_the_decoder() {
        for rgb in [[255, 255, 255], [0, 0, 0], [200, 30, 40], [10, 90, 220]] {
            let rgba: Vec<u8> = [rgb[0], rgb[1], rgb[2], 255].repeat(16);
            let picture = from_rgba(4, 4, &rgba);
            let mut back = Vec::new();
            picture.rgba_into(4, 4, false, &mut back);
            for (a, b) in back[..3].iter().zip(rgb) {
                assert!(a.abs_diff(b) <= 3, "{rgb:?} -> {:?}", &back[..3]);
            }
        }
    }

    fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out.resize(out.len().next_multiple_of(2), 0);
        out
    }

    fn list(kind: &[u8], parts: &[Vec<u8>]) -> Vec<u8> {
        let mut body = kind.to_vec();
        body.extend(parts.concat());
        chunk(b"LIST", &body)
    }

    /// An AVI of `frames` (24-bit, bottom row first) with 16-bit mono sound.
    pub(crate) fn avi(width: u32, height: u32, frames: &[Vec<u8>], sound: &[i16]) -> Vec<u8> {
        let mut head = vec![0u8; 48];
        head[..4].copy_from_slice(b"vids");
        head[20..24].copy_from_slice(&1u32.to_le_bytes());
        head[24..28].copy_from_slice(&25u32.to_le_bytes());
        let mut format = vec![0u8; 40];
        format[..4].copy_from_slice(&40u32.to_le_bytes());
        format[4..8].copy_from_slice(&width.to_le_bytes());
        format[8..12].copy_from_slice(&height.to_le_bytes());
        format[14..16].copy_from_slice(&24u16.to_le_bytes());
        let video = list(b"strl", &[chunk(b"strh", &head), chunk(b"strf", &format)]);
        head[..4].copy_from_slice(b"auds");
        let mut wave = Vec::new();
        for v in [1u16, 1] {
            wave.extend_from_slice(&v.to_le_bytes());
        }
        for v in [8000u32, 16000] {
            wave.extend_from_slice(&v.to_le_bytes());
        }
        for v in [2u16, 16] {
            wave.extend_from_slice(&v.to_le_bytes());
        }
        let audio = list(b"strl", &[chunk(b"strh", &head), chunk(b"strf", &wave)]);
        let samples: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut movi: Vec<Vec<u8>> = frames.iter().map(|f| chunk(b"00db", f)).collect();
        movi.insert(1, chunk(b"01wb", &samples));
        let mut body = b"AVI ".to_vec();
        body.extend(list(b"hdrl", &[video, audio]));
        body.extend(list(b"movi", &movi));
        chunk(b"RIFF", &body)
    }

    #[test]
    fn an_avi_without_compression_is_read() {
        let row = |c: [u8; 3]| c.repeat(4);
        // The first row of the file is the lowest of the picture.
        let one: Vec<u8> = [row([0, 0, 0]), row([0, 0, 0]), row([255; 3]), row([255; 3])].concat();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.avi");
        std::fs::write(&path, avi(4, 4, &[one, Vec::new()], &[5, -5])).unwrap();
        let mut file = AviFile::open(&path).unwrap();
        file.readable().unwrap();
        assert_eq!((file.size(), file.rate()), ((4, 4), Some((25, 1))));
        let first = file.next().unwrap().unwrap();
        assert_eq!((first.planes[0][0], first.planes[0][15]), (235, 16));
        assert_eq!(file.next().unwrap().unwrap(), first);
        assert!(file.next().unwrap().is_none());
        let sound = file.sound().unwrap().unwrap();
        assert_eq!(
            super::super::input::read_wav(&sound).unwrap().samples,
            [5, -5]
        );
    }

    #[test]
    fn pictures_of_a_folder_follow_their_numbers() {
        let dir = tempfile::tempdir().unwrap();
        for (name, v) in [("f10.png", 200u8), ("f9.png", 100)] {
            let png = crate::resource::pixels::encode_png(4, 2, &[v, v, v, 255].repeat(8)).unwrap();
            std::fs::write(dir.path().join(name), png).unwrap();
        }
        let mut folder = ImageFolder::open(dir.path()).unwrap();
        assert_eq!(folder.size(), (4, 2));
        let first = folder.next().unwrap().unwrap();
        let second = folder.next().unwrap().unwrap();
        assert!(first.planes[0][0] < second.planes[0][0]);
        assert!(folder.next().unwrap().is_none());
    }
}
