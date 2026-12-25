//! Sound import: an EA-XAS v1 encoder, SNR/SNS and SNU writers, and sound
//! replacement inside `sbk` banks.
//!
//! The encoder is the exact inverse of [`audio::decode_xas_frame`]: for each
//! group of 32 samples it tries all four predictors and all sixteen shifts,
//! quantises in a closed loop (prediction from the decoded samples, as the
//! decoder sees them) and keeps the combination with the smallest squared
//! error. Input of any rate and channel count is first converted to the
//! format of the sound being replaced ([`fit_pcm`]).

use crate::resource::audio::{self, CODEC_XAS1, Sample, SnrHeader, decode_xas_frame, parse_sbk};
use crate::resource::video::input::Pcm;
use crate::{Error, Result, io};

const XAS_FRAME: usize = 0x4C;
const XAS_SAMPLES: usize = 128;
const COEFS: [(i32, i32); 4] = [(0, 0), (240, 0), (460, -208), (392, -220)];

/// Most samples one SNR header can describe (29 bits).
pub const MAX_SAMPLE_COUNT: usize = 0x1FFF_FFFF;
/// Highest sample rate of the SNR header (18 bits).
pub const MAX_SAMPLE_RATE: u32 = 0x3_FFFF;

impl SnrHeader {
    /// The 8- or 12-byte big-endian header.
    pub fn to_bytes(&self) -> Vec<u8> {
        let a = (self.version as u32 & 0xF) << 28
            | (self.codec as u32 & 0xF) << 24
            | ((self.channels as u32).saturating_sub(1) & 0x3F) << 18
            | self.sample_rate & 0x3_FFFF;
        let b = (self.kind as u32 & 3) << 30
            | (self.loop_start.is_some() as u32) << 29
            | self.sample_count & 0x1FFF_FFFF;
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(&a.to_be_bytes());
        out.extend_from_slice(&b.to_be_bytes());
        if let Some(start) = self.loop_start {
            out.extend_from_slice(&start.to_be_bytes());
        }
        out
    }
}

/// A coding of one group: error, coefficient index, shift, nibbles, decoded samples.
type Candidate = (i64, usize, i32, [u8; 30], [i16; 32]);

/// Encodes one group of 32 samples into its 4-byte header and 30 nibbles.
/// Returns the header and the nibbles; `out` receives the decoded samples.
fn encode_group(input: &[i16; 32], out: &mut [i16; 32]) -> ([u8; 4], [u8; 30]) {
    // The first two samples are stored with their low nibble replaced.
    let keep = |v: i16| ((v as i32 + 8).min(i16::MAX as i32) & !0xF) as i16;
    let s0 = keep(input[0]);
    let s1 = keep(input[1]);
    let mut best: Option<Candidate> = None;
    for (ci, &(c1, c2)) in COEFS.iter().enumerate() {
        for sn in 0..16i32 {
            let shift = 20 - sn;
            let mut s = [0i16; 32];
            s[0] = s0;
            s[1] = s1;
            let mut nibbles = [0u8; 30];
            let mut err = 0i64;
            for i in 2..32 {
                let pred = s[i - 1] as i32 * c1 + s[i - 2] as i32 * c2;
                let want = input[i] as i64 * 256 - pred as i64;
                let step = 1i64 << shift;
                let n = (want as f64 / step as f64).round().clamp(-8.0, 7.0) as i32;
                let v = (((n << 28) >> 28 << shift) + pred + 0x80) >> 8;
                let v = v.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                s[i] = v;
                nibbles[i - 2] = (n & 0xF) as u8;
                let d = v as i64 - input[i] as i64;
                err += d * d;
                if best.as_ref().is_some_and(|b| err >= b.0) {
                    break;
                }
            }
            if best.as_ref().is_none_or(|b| err < b.0) {
                best = Some((err, ci, sn, nibbles, s));
            }
        }
    }
    let (_, ci, sn, nibbles, s) = best.expect("at least one candidate");
    *out = s;
    let h0 = (s0 as u16 & !0xF) | ci as u16;
    let h1 = (s1 as u16 & !0xF) | sn as u16;
    let mut header = [0u8; 4];
    header[..2].copy_from_slice(&h0.to_le_bytes());
    header[2..].copy_from_slice(&h1.to_le_bytes());
    (header, nibbles)
}

/// Encodes 128 samples of one channel into an EA-XAS v1 frame.
pub fn encode_xas_frame(samples: &[i16; XAS_SAMPLES]) -> [u8; XAS_FRAME] {
    let mut frame = [0u8; XAS_FRAME];
    let mut decoded = [0i16; 32];
    for group in 0..4 {
        let input: &[i16; 32] = samples[group * 32..group * 32 + 32].try_into().unwrap();
        let (header, nibbles) = encode_group(input, &mut decoded);
        frame[4 * group..4 * group + 4].copy_from_slice(&header);
        for row in 0..15 {
            frame[16 + 4 * row + group] = nibbles[2 * row] << 4 | nibbles[2 * row + 1];
        }
    }
    frame
}

/// Encodes interleaved PCM into EA-XAS frames: for every 128 samples, one frame
/// per channel in channel order. The last frame is padded with silence.
pub fn encode_xas(pcm: &[i16], channels: usize) -> Vec<u8> {
    let channels = channels.max(1);
    let total = pcm.len() / channels;
    let frames = total.div_ceil(XAS_SAMPLES);
    let mut out = Vec::with_capacity(frames * channels * XAS_FRAME);
    let mut buf = [0i16; XAS_SAMPLES];
    for f in 0..frames {
        for c in 0..channels {
            for (i, b) in buf.iter_mut().enumerate() {
                let at = f * XAS_SAMPLES + i;
                *b = if at < total {
                    pcm[at * channels + c]
                } else {
                    0
                };
            }
            out.extend_from_slice(&encode_xas_frame(&buf));
        }
    }
    out
}

/// Frames per SNS block, as in the game's files: a shorter first block (13
/// stereo or 26 mono frames, 1984 bytes), then blocks of about 2 KB.
fn block_frames(channels: usize, first: bool) -> usize {
    match (channels, first) {
        (1, true) => 26,
        (1, false) => 27,
        (2, true) => 13,
        (2, false) => 14,
        (c, true) => (1984 / (XAS_FRAME * c)).max(1),
        (c, false) => (2136 / (XAS_FRAME * c)).max(1),
    }
}

/// How a new sample is described.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleSpec {
    pub channels: u8,
    pub sample_rate: u32,
    /// 0 RAM (banks), 1 stream (`.snu`).
    pub kind: u8,
    pub loop_start: Option<u32>,
}

impl SampleSpec {
    /// The format of an existing sample; the loop is kept when it fits.
    pub fn like(header: &SnrHeader) -> Self {
        Self {
            channels: header.channels,
            sample_rate: header.sample_rate,
            kind: header.kind,
            loop_start: header.loop_start,
        }
    }
}

/// What part of a new recording loops.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum LoopChoice {
    /// All of it when the sound it replaces loops, else nothing. The point
    /// the old sound loops from says nothing about the new recording.
    #[default]
    Like,
    /// Plays once.
    None,
    /// The whole recording.
    Whole,
    /// The loop the file itself marks.
    File,
    /// From this second to the end; the part before is heard once. Only
    /// streamed sounds have such loops.
    From(f64),
}

impl std::str::FromStr for LoopChoice {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "like" => Ok(Self::Like),
            "none" | "no" => Ok(Self::None),
            "whole" | "all" => Ok(Self::Whole),
            "file" => Ok(Self::File),
            other => other
                .parse()
                .ok()
                .filter(|s: &f64| s.is_finite() && *s >= 0.0)
                .map(Self::From)
                .ok_or_else(|| {
                    format!(
                        "`{text}`: give `none`, `whole`, `file` (the loop the file marks) or the \
                         second the loop starts at (`like`: loop the whole sound when the old one \
                         loops)"
                    )
                }),
        }
    }
}

impl LoopChoice {
    /// The loop start of a sound of `frames` samples that replaces `old`.
    pub fn start(self, old: &SampleSpec, frames: usize) -> Result<Option<u32>> {
        let start = match self {
            Self::Like => return Ok(old.loop_start.map(|_| 0)),
            Self::None => return Ok(None),
            Self::Whole => return Ok(Some(0)),
            Self::File => {
                return Err(Error::InvalidArgument(
                    "samples without their file have no marked loop".into(),
                ));
            }
            Self::From(seconds) => (seconds * f64::from(old.sample_rate)).round(),
        };
        if start >= frames as f64 {
            return Err(Error::InvalidArgument(format!(
                "the loop starts at {:.3} s, the sound ends at {:.3} s",
                start / f64::from(old.sample_rate),
                frames as f64 / f64::from(old.sample_rate)
            )));
        }
        if start > 0.0 && old.kind == 0 {
            return Err(Error::InvalidArgument(
                "a sound of a bank loops as a whole: only streamed sounds have a part before \
                 the loop"
                    .into(),
            ));
        }
        Ok(Some(start as u32))
    }
}

/// `pcm` in the format of the sound it replaces, and how to write it.
fn fit_like(pcm: &Pcm, header: &SnrHeader, looped: LoopChoice) -> Result<(Pcm, SampleSpec)> {
    let mut spec = SampleSpec::like(header);
    let fitted = fit_pcm(pcm, spec.channels, spec.sample_rate);
    spec.loop_start = looped.start(&spec, fitted.frames())?;
    Ok((fitted, spec))
}

/// What to say when a recording of `from` channels goes into a sound of
/// `to`: the game's sounds of four and six channels are pairs of channels.
pub fn channel_note(from: u16, to: u8) -> Option<String> {
    (to > 2 && from != u16::from(to)).then(|| {
        format!(
            "the sound has {to} channels, pairs of left and right: the first is the full mix, \
             the others are versions of it that scripts of the game fade separately. Every pair \
             gets the same {}; a file of {to} channels sets each pair",
            if from == 1 {
                "mono recording"
            } else {
                "left and right"
            }
        )
    })
}

fn check(pcm: &Pcm, spec: &SampleSpec) -> Result<usize> {
    if pcm.channels as u8 != spec.channels || pcm.sample_rate != spec.sample_rate {
        return Err(Error::InvalidArgument(format!(
            "PCM is {} Hz, {} channel(s); the sample needs {} Hz, {} channel(s)",
            pcm.sample_rate, pcm.channels, spec.sample_rate, spec.channels
        )));
    }
    if spec.channels == 0 || spec.channels > 64 || spec.sample_rate > MAX_SAMPLE_RATE {
        return Err(Error::InvalidArgument(
            "bad channel count or sample rate".into(),
        ));
    }
    let n = pcm.frames();
    if n == 0 {
        return Err(Error::InvalidArgument("the sound is empty".into()));
    }
    if n > MAX_SAMPLE_COUNT {
        return Err(Error::InvalidArgument("the sound is too long".into()));
    }
    Ok(n)
}

/// SNS blocks for `pcm` (already in the format of `spec`).
pub fn build_sns(pcm: &Pcm, spec: &SampleSpec) -> Result<Vec<u8>> {
    let n = check(pcm, spec)?;
    let ch = spec.channels as usize;
    let data = encode_xas(&pcm.samples, ch);
    let frame_bytes = XAS_FRAME * ch;
    let total_frames = n.div_ceil(XAS_SAMPLES);
    let mut out = Vec::with_capacity(data.len() + total_frames * 8 / 13 + 16);
    let mut frame = 0;
    let mut done = 0;
    while frame < total_frames {
        let count = block_frames(ch, frame == 0).min(total_frames - frame);
        let samples = (count * XAS_SAMPLES).min(n - done);
        let last = frame + count == total_frames;
        let size = 8 + count * frame_bytes;
        let flag = if last { 0x80u32 } else { 0 };
        out.extend_from_slice(&(flag << 24 | size as u32).to_be_bytes());
        out.extend_from_slice(&(samples as u32).to_be_bytes());
        out.extend_from_slice(&data[frame * frame_bytes..(frame + count) * frame_bytes]);
        frame += count;
        done += samples;
    }
    Ok(out)
}

/// A complete sample of an `sbk` bank: the SNR header and one block without
/// the end flag, as all 2187 samples of the game's common bank have. Of
/// several blocks the game plays only the first.
pub fn build_inline(pcm: &Pcm, spec: &SampleSpec) -> Result<Vec<u8>> {
    let n = check(pcm, spec)?;
    let data = encode_xas(&pcm.samples, spec.channels as usize);
    bank_sample(&header_for(spec, n), &[&data])
}

fn bank_sample(header: &SnrHeader, frames: &[&[u8]]) -> Result<Vec<u8>> {
    let size = 8 + frames.iter().map(|f| f.len()).sum::<usize>();
    if size > 0xFF_FFFF {
        return Err(Error::InvalidArgument(
            "the sound is too long for a bank (16 MB): make it a streamed sound".into(),
        ));
    }
    let mut out = header.to_bytes();
    out.extend_from_slice(&(size as u32).to_be_bytes());
    out.extend_from_slice(&header.sample_count.to_be_bytes());
    for part in frames {
        out.extend_from_slice(part);
    }
    Ok(out)
}

/// A sample of a bank that toolkits up to 1.4.2 wrote in several blocks, put
/// into one; `None` when it is as the game wants it.
pub fn joined_sample(sample: &[u8]) -> Option<Vec<u8>> {
    let old = Sample::parse_inline(sample, 0).ok()?;
    if old.blocks.len() < 2 {
        return None;
    }
    let frame = XAS_FRAME * old.header.channels as usize;
    let whole = |b: &audio::SnsBlock<'_>| b.data.len() == b.samples as usize / XAS_SAMPLES * frame;
    let (_, first) = old.blocks.split_last()?;
    if !first.iter().all(whole) {
        return None;
    }
    let parts: Vec<&[u8]> = old.blocks.iter().map(|b| b.data).collect();
    bank_sample(&old.header, &parts).ok()
}

fn header_for(spec: &SampleSpec, n: usize) -> SnrHeader {
    SnrHeader {
        version: 0,
        codec: CODEC_XAS1,
        channels: spec.channels,
        sample_rate: spec.sample_rate,
        kind: spec.kind,
        sample_count: n as u32,
        loop_start: spec
            .loop_start
            .map(|s| if (s as usize) < n { s } else { 0 }),
    }
}

/// Grows the last block of the run of blocks at `at` (to the end of `out`)
/// until `out` is a multiple of `align` bytes after `base`: the decoder
/// reads only the frames it needs.
fn pad_run(out: &mut Vec<u8>, mut at: usize, base: usize, align: usize) -> Result<()> {
    let len = out.len() - base;
    let pad = len.next_multiple_of(align) - len;
    if pad == 0 {
        return Ok(());
    }
    loop {
        let head = io::read_u32(out, at, io::Endian::Big)?;
        let size = (head & 0xFF_FFFF) as usize;
        if head >> 24 == 0x80 {
            let grown = (head & 0xFF00_0000) | (size + pad) as u32;
            out[at..at + 4].copy_from_slice(&grown.to_be_bytes());
            break;
        }
        at += size;
    }
    out.resize(out.len() + pad, 0);
    Ok(())
}

/// An `.snu` file for the streamed audio of the `.viv` archives. From
/// `template` (the `.snu` being replaced) the flags byte 1, the field at 0x0C
/// and the metadata between the header and the SNS blocks (speech files keep
/// their subtitles there, an `LCH2` chunk) are kept; the duration field at 4
/// is set to the new length in milliseconds. The file is padded to a multiple
/// of 16 bytes inside the last block, as the game's files are. A loop that
/// starts after sample 0 has its blocks apart, with their offset in the header
/// (see [`audio`]).
pub fn build_snu(pcm: &Pcm, spec: &SampleSpec, template: Option<&[u8]>) -> Result<Vec<u8>> {
    let n = check(pcm, spec)?;
    let header = header_for(spec, n);
    let mut out = vec![0u8; 0x10];
    out[0] = 3;
    out[3] = spec.channels;
    if let Some(t) = template.filter(|t| t.len() >= 0x10 && t[0] == 3) {
        out[1] = t[1];
        out[0x0C..0x10].copy_from_slice(&t[0x0C..0x10]);
    }
    let ms = (n as u64 * 1000 / spec.sample_rate as u64) as u32;
    out[4..8].copy_from_slice(&ms.to_le_bytes());
    out.extend_from_slice(&header.to_bytes());
    out.resize(0x20, 0);
    if let Some(t) = template.filter(|t| t.len() >= 0x20 && t[0] == 3) {
        let start = io::read_u32(t, 8, io::Endian::Little)? as usize;
        if (0x20..=t.len()).contains(&start) {
            out.extend_from_slice(&t[0x20..start]);
        }
    }
    let blocks_at = out.len();
    out[8..12].copy_from_slice(&(blocks_at as u32).to_le_bytes());
    let part = |from: usize, to: usize| Pcm {
        channels: pcm.channels,
        sample_rate: pcm.sample_rate,
        samples: pcm.samples[from * spec.channels as usize..to * spec.channels as usize].to_vec(),
    };
    match header.loop_start.map(|s| s as usize).filter(|&s| s > 0) {
        None => {
            out.extend_from_slice(&build_sns(pcm, spec)?);
            pad_run(&mut out, blocks_at, 0, 16)?;
        }
        Some(intro) => {
            out.extend_from_slice(&build_sns(&part(0, intro), spec)?);
            pad_run(&mut out, blocks_at, blocks_at, 64)?;
            let loop_at = out.len();
            let offset = (loop_at - blocks_at) as u32;
            out[0x1C..0x20].copy_from_slice(&offset.to_be_bytes());
            out.extend_from_slice(&build_sns(&part(intro, n), spec)?);
            pad_run(&mut out, loop_at, blocks_at, 64)?;
        }
    }
    Ok(out)
}

/// Converts PCM to `channels` and `sample_rate`: mono is duplicated, extra
/// channels are mixed down (odd channels left, even right), a stereo recording
/// goes to every pair of a sound of four or six channels ([`channel_note`]),
/// the rate is converted with a windowed-sinc filter.
pub fn fit_pcm(pcm: &Pcm, channels: u8, sample_rate: u32) -> Pcm {
    let from = pcm.channels.max(1) as usize;
    let to = channels.max(1) as usize;
    let n = pcm.frames();
    let mut planes: Vec<Vec<i16>> = vec![Vec::with_capacity(n); to];
    for i in 0..n {
        let s = &pcm.samples[i * from..(i + 1) * from];
        for (c, plane) in planes.iter_mut().enumerate() {
            let v = if from == to {
                s[c] as i32
            } else if to == 1 {
                s.iter().map(|&v| v as i32).sum::<i32>() / from as i32
            } else if from == 1 {
                s[0] as i32
            } else if to == 2 {
                let picked: Vec<i32> = s.iter().skip(c).step_by(2).map(|&v| v as i32).collect();
                picked.iter().sum::<i32>() / picked.len().max(1) as i32
            } else {
                // Left to the even channels, right to the odd ones.
                s[if c < from { c } else { c % 2 }] as i32
            };
            plane.push(v as i16);
        }
    }
    let planes: Vec<Vec<i16>> = planes
        .into_iter()
        .map(|p| crate::resource::video::resample(&p, pcm.sample_rate, sample_rate))
        .collect();
    let len = planes.iter().map(Vec::len).min().unwrap_or(0);
    let mut samples = Vec::with_capacity(len * to);
    for i in 0..len {
        for p in &planes {
            samples.push(p[i]);
        }
    }
    Pcm {
        channels: to as u16,
        sample_rate,
        samples,
    }
}

/// Quality of a round trip: signal-to-noise ratio and peak SNR in dB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quality {
    pub snr_db: f64,
    pub psnr_db: f64,
    pub max_error: i32,
}

/// Compares `decoded` with `reference` (same length and layout).
pub fn quality(reference: &[i16], decoded: &[i16]) -> Quality {
    let mut signal = 0f64;
    let mut noise = 0f64;
    let mut max_error = 0;
    for (&a, &b) in reference.iter().zip(decoded) {
        signal += (a as f64).powi(2);
        let d = a as i32 - b as i32;
        noise += (d as f64).powi(2);
        max_error = max_error.max(d.abs());
    }
    let n = reference.len().min(decoded.len()).max(1) as f64;
    let db = |x: f64| {
        if noise == 0.0 {
            f64::INFINITY
        } else {
            10.0 * x.log10()
        }
    };
    Quality {
        snr_db: db(signal / noise.max(1e-12)),
        psnr_db: db(32767f64.powi(2) * n / noise.max(1e-12)),
        max_error,
    }
}

/// Decodes the SNS blocks of an encoded sample (`build_inline` output).
pub fn decode_inline(data: &[u8]) -> Result<Vec<i16>> {
    Sample::parse_inline(data, 0)?.decode()
}

/// Rebuilds an `sbk` bank with the sound at list position `position` (as
/// returned by [`parse_sbk`]) replaced by `sample` (SNR header and SNS
/// blocks). The `sdat` table keeps its order; samples are laid out again with
/// the original alignment and the header's `sdat` size fields are updated.
pub fn replace_sbk_sound(bank: &[u8], position: usize, sample: &[u8]) -> Result<Vec<u8>> {
    let le = io::Endian::Little;
    let sounds = parse_sbk(bank)?;
    if position >= sounds.len() {
        return Err(Error::InvalidArgument(format!(
            "the bank has {} sound(s), there is no sound {position}",
            sounds.len()
        )));
    }
    Sample::parse_inline(sample, 0)?;
    let sdat = io::read_u32(bank, 0x10, le)? as usize;
    let count = sounds.len();
    let table_end = sdat + 8 + 16 * count;
    // Original sample starts relative to sdat, in table order.
    let offsets: Vec<usize> = (0..count)
        .map(|i| io::read_u32(bank, sdat + 8 + 16 * i + 8, le).map(|o| o as usize))
        .collect::<Result<_>>()?;
    let align = offsets
        .iter()
        .map(|&o| 1usize << o.trailing_zeros().min(12))
        .min()
        .unwrap_or(4)
        .max(4);
    // Samples in the order of their data, so the layout stays the same.
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_by_key(|&i| offsets[i]);
    let mut out = bank[..table_end].to_vec();
    let mut new_offsets = vec![0usize; count];
    let first = order
        .first()
        .map(|&i| sdat + offsets[i])
        .unwrap_or(table_end);
    // Keep whatever lies between the table and the first sample.
    if first > table_end {
        out.extend_from_slice(io::slice(bank, table_end, first - table_end)?);
    }
    for &i in &order {
        let at = sdat + (out.len() - sdat).next_multiple_of(align);
        out.resize(at, 0);
        new_offsets[i] = at - sdat;
        if i == position {
            out.extend_from_slice(sample);
        } else {
            // A sound an older toolkit put there is put right on the way.
            let old = &bank[sounds[i].sample.range.clone()];
            match joined_sample(old) {
                Some(joined) => out.extend_from_slice(&joined),
                None => out.extend_from_slice(old),
            }
        }
    }
    // Trailing bytes after the last sample (padding) are kept as padding.
    let last = order
        .last()
        .map(|&i| sounds[i].sample.range.end)
        .unwrap_or(table_end);
    let tail = bank.len().saturating_sub(last);
    out.resize(out.len() + tail, 0);
    for (i, &o) in new_offsets.iter().enumerate() {
        let at = sdat + 8 + 16 * i + 8;
        out[at..at + 4].copy_from_slice(&(o as u32).to_le_bytes());
    }
    let new_size = (out.len() - sdat) as u32;
    let old_size = io::read_u32(bank, 0x14, le)?;
    out[0x14..0x18].copy_from_slice(&new_size.to_le_bytes());
    if io::read_u32(bank, 0x0C, le)? == old_size {
        out[0x0C..0x10].copy_from_slice(&new_size.to_le_bytes());
    }
    Ok(out)
}

/// Encodes `pcm` (any format) for the slot of an existing sample: converted to
/// the sample's channels and rate, looped as a whole when the sample loops.
pub fn encode_like(pcm: &Pcm, header: &SnrHeader) -> Result<(Pcm, Vec<u8>)> {
    encode_like_with(pcm, header, LoopChoice::Like)
}

/// [`encode_like`] with a loop of the caller's choice.
pub fn encode_like_with(
    pcm: &Pcm,
    header: &SnrHeader,
    looped: LoopChoice,
) -> Result<(Pcm, Vec<u8>)> {
    let (fitted, spec) = fit_like(pcm, header, looped)?;
    let data = build_inline(&fitted, &spec)?;
    Ok((fitted, data))
}

/// Decodes a frame produced by the encoder; used by tests and quality checks.
pub fn roundtrip_frame(samples: &[i16; XAS_SAMPLES]) -> [i16; XAS_SAMPLES] {
    let mut out = [0i16; XAS_SAMPLES];
    decode_xas_frame(&encode_xas_frame(samples), &mut out);
    out
}

/// Encodes PCM for a streamed `.snu` slot, keeping the format of `original`;
/// looped as a whole when `original` loops.
pub fn encode_snu_like(pcm: &Pcm, original: &[u8]) -> Result<Vec<u8>> {
    encode_snu_like_with(pcm, original, LoopChoice::Like)
}

/// [`encode_snu_like`] with a loop of the caller's choice.
pub fn encode_snu_like_with(pcm: &Pcm, original: &[u8], looped: LoopChoice) -> Result<Vec<u8>> {
    let sample = audio::Sample::parse_snu(original)?;
    let (fitted, spec) = fit_like(pcm, &sample.header, looped)?;
    build_snu(&fitted, &spec, Some(original))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(n: usize, rate: u32, freq: f64, amp: f64) -> Vec<i16> {
        (0..n)
            .map(|i| {
                let t = i as f64 / rate as f64;
                (amp * (2.0 * std::f64::consts::PI * freq * t).sin()) as i16
            })
            .collect()
    }

    #[test]
    fn header_round_trips() {
        let h = SnrHeader {
            version: 0,
            codec: CODEC_XAS1,
            channels: 2,
            sample_rate: 32000,
            kind: 1,
            sample_count: 7_821_632,
            loop_start: Some(0),
        };
        let bytes = h.to_bytes();
        assert_eq!(bytes[..8], [0x04, 0x04, 0x7D, 0x00, 0x60, 0x77, 0x59, 0x40]);
        assert_eq!(SnrHeader::parse(&bytes, 0).unwrap(), h);
    }

    #[test]
    fn frame_encoding_is_close_and_stable() {
        let pcm = tone(128, 22050, 440.0, 12000.0);
        let input: [i16; 128] = pcm.try_into().unwrap();
        let once = roundtrip_frame(&input);
        let q = quality(&input, &once);
        assert!(q.snr_db > 25.0, "{q:?}");
        // Encoding decoded data again changes little.
        let twice = roundtrip_frame(&once);
        assert!(quality(&once, &twice).snr_db > 30.0);
        // Silence stays silence.
        assert_eq!(roundtrip_frame(&[0; 128]), [0; 128]);
    }

    #[test]
    fn inline_sample_decodes_to_input_length() {
        let samples: Vec<i16> = tone(5000, 24000, 300.0, 9000.0)
            .into_iter()
            .flat_map(|v| [v, v / 2])
            .collect();
        let pcm = Pcm {
            channels: 2,
            sample_rate: 24000,
            samples,
        };
        let spec = SampleSpec {
            channels: 2,
            sample_rate: 24000,
            kind: 0,
            loop_start: None,
        };
        let data = build_inline(&pcm, &spec).unwrap();
        let sample = Sample::parse_inline(&data, 0).unwrap();
        assert_eq!(sample.header.sample_count, 5000);
        assert_eq!(sample.range, 0..data.len());
        let decoded = sample.decode().unwrap();
        assert_eq!(decoded.len(), 10000);
        assert!(quality(&pcm.samples, &decoded).snr_db > 25.0);
        // One block without the end flag, as in the game's banks.
        assert_eq!(sample.blocks.len(), 1);
        assert_eq!(sample.blocks[0].samples, 5000);
        assert!(!sample.blocks[0].last);
        assert_eq!(joined_sample(&data), None);
        // What toolkits wrote before: blocks of 13 and 14 frames.
        let mut split = sample.header.to_bytes();
        split.extend_from_slice(&build_sns(&pcm, &spec).unwrap());
        let old = Sample::parse_inline(&split, 0).unwrap();
        assert_eq!(old.blocks[0].samples, 13 * 128);
        assert_eq!(old.blocks[0].data.len(), 1976);
        assert!(old.blocks.last().unwrap().last);
        assert_eq!(joined_sample(&split), Some(data));
    }

    #[test]
    fn snu_keeps_template_fields() {
        let pcm = Pcm {
            channels: 1,
            sample_rate: 32000,
            samples: tone(32000, 32000, 1000.0, 8000.0),
        };
        let mut template = vec![0u8; 0x20];
        template[0] = 3;
        template[1] = 8;
        template[0x0C] = 0x80;
        let spec = SampleSpec {
            channels: 1,
            sample_rate: 32000,
            kind: 1,
            loop_start: None,
        };
        let snu = build_snu(&pcm, &spec, Some(&template)).unwrap();
        assert_eq!(snu.len() % 16, 0);
        assert_eq!(snu[1], 8);
        assert_eq!(snu[3], 1);
        assert_eq!(snu[0x0C], 0x80);
        assert_eq!(u32::from_le_bytes(snu[4..8].try_into().unwrap()), 1000);
        let sample = Sample::parse_snu(&snu).unwrap();
        assert_eq!(sample.decode().unwrap().len(), 32000);
    }

    /// A05-01: a loop after an introduction is written as the game has it and
    /// read back whole; a replaced sound loops where the caller says.
    #[test]
    fn a_loop_with_an_introduction_has_two_runs() {
        let pcm = Pcm {
            channels: 2,
            sample_rate: 44100,
            samples: tone(20_000, 44100, 500.0, 9000.0)
                .into_iter()
                .flat_map(|v| [v, -v])
                .collect(),
        };
        let spec = SampleSpec {
            channels: 2,
            sample_rate: 44100,
            kind: 1,
            loop_start: Some(2033),
        };
        let snu = build_snu(&pcm, &spec, None).unwrap();
        let sample = Sample::parse_snu(&snu).unwrap();
        assert_eq!(sample.header.loop_start, Some(2033));
        let offset = u32::from_be_bytes(snu[0x1C..0x20].try_into().unwrap()) as usize;
        assert_eq!(offset, 2496, "as in puerto_rico of the game");
        let last: Vec<usize> = (0..sample.blocks.len())
            .filter(|&i| sample.blocks[i].last)
            .collect();
        assert_eq!(last, [1, sample.blocks.len() - 1]);
        let decoded = sample.decode().unwrap();
        assert_eq!(decoded.len(), pcm.samples.len());
        assert!(quality(&pcm.samples, &decoded).snr_db > 25.0);

        let written = |choice| {
            let new = encode_snu_like_with(&pcm, &snu, choice).unwrap();
            let sample = Sample::parse_snu(&new).unwrap();
            assert_eq!(sample.decode().unwrap().len(), pcm.samples.len());
            sample.header.loop_start
        };
        // The old point means nothing in the new recording.
        assert_eq!(written(LoopChoice::Like), Some(0));
        assert_eq!(written(LoopChoice::None), None);
        assert_eq!(written(LoopChoice::From(0.1)), Some(4410));
        assert!(encode_snu_like_with(&pcm, &snu, LoopChoice::From(1.0)).is_err());
        let bank = SnrHeader {
            kind: 0,
            ..sample.header
        };
        assert!(encode_like_with(&pcm, &bank, LoopChoice::From(0.1)).is_err());
        assert_eq!("none".parse(), Ok(LoopChoice::None));
        assert_eq!("2.5".parse(), Ok(LoopChoice::From(2.5)));
        assert!("-1".parse::<LoopChoice>().is_err());
        // A loop offset past the end is an error, not a shorter sound.
        let mut broken = snu.clone();
        broken[0x1C..0x20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(Sample::parse_snu(&broken).is_err());
    }

    /// A05-02: the left channel is heard in every pair.
    #[test]
    fn stereo_goes_to_every_pair_of_channels() {
        let pcm = Pcm {
            channels: 2,
            sample_rate: 32000,
            samples: [5000, 0].repeat(200),
        };
        for channels in [4u8, 6] {
            let fitted = fit_pcm(&pcm, channels, 32000);
            let frame = &fitted.samples[..channels as usize];
            assert!(
                frame
                    .iter()
                    .enumerate()
                    .all(|(c, &v)| v == if c % 2 == 0 { 5000 } else { 0 }),
                "{frame:?}"
            );
        }
        assert!(channel_note(2, 4).is_some());
        assert_eq!(channel_note(4, 4), None);
        assert_eq!(channel_note(1, 2), None);
    }

    #[test]
    fn fit_pcm_converts_channels_and_rate() {
        let pcm = Pcm {
            channels: 2,
            sample_rate: 44100,
            samples: [1000, 3000].repeat(44100),
        };
        let mono = fit_pcm(&pcm, 1, 22050);
        assert_eq!(mono.channels, 1);
        assert!((mono.frames() as i64 - 22050).abs() <= 1);
        assert!(
            mono.samples[100..200]
                .iter()
                .all(|&v| (v - 2000).abs() <= 2)
        );
        let stereo = fit_pcm(&mono, 2, 22050);
        assert_eq!(stereo.samples[200], stereo.samples[201]);
    }

    fn bank(samples: &[Vec<u8>]) -> Vec<u8> {
        let mut d = vec![0u8; 0x20];
        d[..4].copy_from_slice(b"sbnk");
        d[0x10..0x14].copy_from_slice(&0x20u32.to_le_bytes());
        d.extend_from_slice(b"sdat");
        d.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        let mut at = 8 + 16 * samples.len();
        let mut body = Vec::new();
        for (i, s) in samples.iter().enumerate() {
            at = at.next_multiple_of(16);
            body.resize(at - 8 - 16 * samples.len(), 0);
            for v in [i as u32, 0x0313_BABE, at as u32, 0xFEED_FEED] {
                d.extend_from_slice(&v.to_le_bytes());
            }
            body.extend_from_slice(s);
            at += s.len();
        }
        d.extend_from_slice(&body);
        let size = (d.len() - 0x20) as u32;
        d[0x0C..0x10].copy_from_slice(&size.to_le_bytes());
        d[0x14..0x18].copy_from_slice(&size.to_le_bytes());
        d
    }

    #[test]
    fn sbk_sound_is_replaced() {
        let spec = SampleSpec {
            channels: 1,
            sample_rate: 22050,
            kind: 0,
            loop_start: None,
        };
        let make = |n: usize, f: f64| {
            let pcm = Pcm {
                channels: 1,
                sample_rate: 22050,
                samples: tone(n, 22050, f, 7000.0),
            };
            build_inline(&pcm, &spec).unwrap()
        };
        let original = bank(&[make(300, 200.0), make(500, 400.0), make(700, 800.0)]);
        let before = parse_sbk(&original).unwrap();
        let new = make(4000, 1000.0);
        let rebuilt = replace_sbk_sound(&original, 1, &new).unwrap();
        let after = parse_sbk(&rebuilt).unwrap();
        assert_eq!(after.len(), 3);
        assert_eq!(after[1].sample.header.sample_count, 4000);
        for i in [0, 2] {
            assert_eq!(
                after[i].sample.decode().unwrap(),
                before[i].sample.decode().unwrap()
            );
            assert_eq!(after[i].index, before[i].index);
        }
        let size = u32::from_le_bytes(rebuilt[0x14..0x18].try_into().unwrap()) as usize;
        assert_eq!(size, rebuilt.len() - 0x20);
        assert_eq!(rebuilt[0x0C..0x10], rebuilt[0x14..0x18]);
        // Putting the original back gives the original bank.
        let orig_sample = &original[before[1].sample.range.clone()];
        assert_eq!(
            replace_sbk_sound(&rebuilt, 1, orig_sample).unwrap(),
            original
        );
        assert!(replace_sbk_sound(&original, 3, &new).is_err());
        assert!(replace_sbk_sound(&original, 0, b"junk").is_err());
    }
}
