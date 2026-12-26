//! Sound files the toolkit reads itself, picked by their content: WAV (every
//! common sample format), AIFF, FLAC, Ogg Vorbis, MP3 and the game's own
//! `.snu`. Everything becomes 16-bit PCM ([`Pcm`]): the game stores its
//! sounds as 4-bit ADPCM, so more bits would not be heard.

use super::audio::Sample;
use super::video::input::{Pcm, read_aiff};
use crate::{Error, Result};

/// Longest sound that is read, in samples of all channels (about 90 minutes
/// of 48 kHz stereo): a damaged header must not ask for all the memory.
const MAX_SAMPLES: usize = 1 << 29;

/// A sound file, decoded.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundFile {
    pub pcm: Pcm,
    /// What the file is, for messages: `WAV, 24 bits`.
    pub format: String,
    /// The loop the file itself marks (WAV `smpl` chunk, `LOOPSTART` and
    /// `LOOPLENGTH` tags of FLAC and Ogg, the header of `.snu`): first
    /// sample and the sample after the last.
    pub loop_points: Option<(usize, usize)>,
    /// Samples louder than full scale that were cut (floating point files).
    pub clipped: usize,
}

fn bad(what: &str, why: impl std::fmt::Display) -> Error {
    Error::InvalidArgument(format!("{what}: {why}"))
}

/// Decodes a sound file. `Ok(None)`: a format that is not read here.
pub fn decode(data: &[u8]) -> Result<Option<SoundFile>> {
    let head = |n: usize| data.get(..n).unwrap_or_default();
    let sound = if (head(4) == b"RIFF" || head(4) == b"RF64")
        && data.get(8..12) == Some(b"WAVE".as_slice())
    {
        read_wave(data)?
    } else if head(4) == b"FORM" {
        read_aiff(data).map(|pcm| plain(pcm, "AIFF"))?
    } else if head(4) == b"fLaC" {
        read_flac(data)?
    } else if head(4) == b"OggS" {
        match read_ogg(data)? {
            Some(sound) => sound,
            None => return Ok(None),
        }
    } else if is_snu(data) {
        read_snu(data)?
    } else if is_mp3(data) {
        read_mp3(data)?
    } else {
        return Ok(None);
    };
    Ok(Some(sound))
}

fn plain(pcm: Pcm, format: &str) -> SoundFile {
    SoundFile {
        pcm,
        format: format.to_owned(),
        loop_points: None,
        clipped: 0,
    }
}

fn finish(
    channels: usize,
    sample_rate: u32,
    mut samples: Vec<i16>,
    format: String,
) -> Result<SoundFile> {
    if channels == 0 || channels > 64 || sample_rate == 0 {
        return Err(bad(&format, "bad channel count or sample rate"));
    }
    samples.truncate(samples.len() / channels * channels);
    Ok(SoundFile {
        pcm: Pcm {
            channels: channels as u16,
            sample_rate,
            samples,
        },
        format,
        loop_points: None,
        clipped: 0,
    })
}

/// A sample of floating point as 16 bits; counts the ones out of range.
fn float(v: f64, clipped: &mut usize) -> i16 {
    if v.abs() > 1.0001 {
        *clipped += 1;
    }
    (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16
}

/// The highest 16 bits of a sample of `bits` bits, rounded.
fn high16(v: i32, bits: u32) -> i16 {
    if bits <= 16 {
        return (v << (16 - bits)) as i16;
    }
    let shift = bits - 16;
    ((i64::from(v) + (1i64 << (shift - 1))) >> shift).min(i64::from(i16::MAX)) as i16
}

// ---------------------------------------------------------------- WAV

struct Format {
    tag: u16,
    channels: usize,
    rate: u32,
    align: usize,
    bits: u32,
    /// Samples per block of the ADPCM formats, from the extra bytes.
    block_samples: usize,
    /// Predictor pairs of MS ADPCM.
    coefs: Vec<(i32, i32)>,
}

fn u16_at(d: &[u8], at: usize) -> u16 {
    d.get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn wave_format(body: &[u8]) -> Option<Format> {
    if body.len() < 16 {
        return None;
    }
    let mut tag = u16_at(body, 0);
    // WAVE_FORMAT_EXTENSIBLE: the format is the start of the GUID.
    if tag == 0xFFFE && body.len() >= 26 {
        tag = u16_at(body, 24);
    }
    let mut coefs = Vec::new();
    if tag == 2 {
        for k in 0..usize::from(u16_at(body, 20)).min(64) {
            coefs.push((
                i32::from(u16_at(body, 22 + 4 * k) as i16),
                i32::from(u16_at(body, 24 + 4 * k) as i16),
            ));
        }
        if coefs.is_empty() {
            coefs = MS_COEFS.to_vec();
        }
    }
    Some(Format {
        tag,
        channels: usize::from(u16_at(body, 2)),
        rate: u32_at(body, 4),
        align: usize::from(u16_at(body, 12)),
        bits: u32::from(u16_at(body, 14)),
        block_samples: usize::from(u16_at(body, 18)),
        coefs,
    })
}

const MS_COEFS: [(i32, i32); 7] = [
    (256, 0),
    (512, -256),
    (0, 0),
    (192, 64),
    (240, 0),
    (460, -208),
    (392, -232),
];

/// RIFF WAVE and RF64: integers of 8 to 32 bits, floats of 32 and 64,
/// A-law, µ-law, MS ADPCM, IMA ADPCM.
fn read_wave(data: &[u8]) -> Result<SoundFile> {
    let mut at = 12;
    let mut format: Option<Format> = None;
    let mut samples: Option<&[u8]> = None;
    let mut loop_points = None;
    let mut facts = None;
    let mut long_data = None;
    while at + 8 <= data.len() {
        let id = &data[at..at + 4];
        let size = u32_at(data, at + 4) as usize;
        // RF64 has the size of the data in `ds64`; recorders that were cut
        // off leave 0 or FFFFFFFF.
        let size = if id == b"data" {
            match long_data {
                Some(n) if size == 0xFFFF_FFFF => n,
                _ => size,
            }
        } else {
            size
        };
        let end = (at + 8).saturating_add(size).min(data.len());
        let body = &data[at + 8..end];
        match id {
            b"fmt " => format = wave_format(body),
            b"ds64" => {
                let bytes = u64::from(u32_at(body, 8)) | (u64::from(u32_at(body, 12)) << 32);
                // The chunk is clipped to the input length above, even on 32-bit hosts.
                long_data = Some(usize::try_from(bytes).unwrap_or(usize::MAX));
            }
            b"fact" => facts = Some(u32_at(body, 0) as usize),
            b"data" => {
                samples.get_or_insert(body);
            }
            b"smpl" if u32_at(body, 28) > 0 && body.len() >= 36 + 24 => {
                let (start, last) = (u32_at(body, 44) as usize, u32_at(body, 48) as usize);
                loop_points = Some((start, last.saturating_add(1)));
            }
            _ => {}
        }
        at = end.saturating_add(size & 1);
    }
    let f = format.ok_or_else(|| Error::malformed("WAV", 0, "no fmt chunk"))?;
    let body = samples.ok_or_else(|| Error::malformed("WAV", 0, "no data chunk"))?;
    if f.channels == 0 || f.channels > 64 || f.rate == 0 {
        return Err(Error::malformed("WAV", 0, "bad format"));
    }
    let mut clipped = 0;
    let bytes = (f.bits as usize).div_ceil(8);
    let name = |what: &str| format!("WAV, {what}");
    let (mut out, what): (Vec<i16>, String) = match (f.tag, f.bits) {
        (1, 1..=8) => (
            body.iter().map(|&b| (i16::from(b) - 128) << 8).collect(),
            name("8 bits"),
        ),
        // Samples of odd widths are kept in the high bits of their bytes.
        (1, 9..=32) => (
            body.chunks_exact(bytes)
                .map(|c| {
                    let mut word = [0u8; 4];
                    word[4 - bytes..].copy_from_slice(c);
                    high16(i32::from_le_bytes(word), 32)
                })
                .collect(),
            name(&format!("{} bits", f.bits)),
        ),
        (3, 32) => (
            body.chunks_exact(4)
                .map(|c| {
                    let v = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    float(f64::from(v), &mut clipped)
                })
                .collect(),
            name("float"),
        ),
        (3, 64) => (
            body.chunks_exact(8)
                .map(|c| {
                    float(
                        f64::from_le_bytes(c.try_into().expect("8 bytes")),
                        &mut clipped,
                    )
                })
                .collect(),
            name("float, 64 bits"),
        ),
        (6, 8) => (body.iter().map(|&b| a_law(b)).collect(), name("A-law")),
        (7, 8) => (body.iter().map(|&b| mu_law(b)).collect(), name("µ-law")),
        (2, 4) => (ms_adpcm(body, &f)?, name("MS ADPCM")),
        (0x11, 4) => (ima_adpcm(body, &f)?, name("IMA ADPCM")),
        (0x55, _) => {
            // An MP3 stream in a WAV file.
            let mut sound = read_mp3(body)?;
            "WAV, MP3".clone_into(&mut sound.format);
            return Ok(sound);
        }
        (tag, bits) => {
            return Err(Error::InvalidArgument(format!(
                "WAV format {tag:#x} with {bits} bits is not supported: save it as PCM"
            )));
        }
    };
    if let (2 | 0x11, Some(n)) = (f.tag, facts)
        && n > 0
    {
        out.truncate(n.saturating_mul(f.channels));
    }
    let mut sound = finish(f.channels, f.rate, out, what)?;
    sound.clipped = clipped;
    sound.loop_points = loop_points.and_then(|l| checked_loop(l, sound.pcm.frames()));
    Ok(sound)
}

/// A loop inside a sound of `frames` samples.
fn checked_loop((start, end): (usize, usize), frames: usize) -> Option<(usize, usize)> {
    let end = end.min(frames);
    (start < end).then_some((start, end))
}

fn a_law(b: u8) -> i16 {
    let b = b ^ 0x55;
    let (exponent, mantissa) = (i32::from(b >> 4 & 7), i32::from(b & 0xF));
    let v = match exponent {
        0 => (mantissa << 4) + 8,
        e => ((mantissa << 4) + 0x108) << (e - 1),
    };
    (if b & 0x80 != 0 { v } else { -v }) as i16
}

fn mu_law(b: u8) -> i16 {
    let b = !b;
    let (exponent, mantissa) = (i32::from(b >> 4 & 7), i32::from(b & 0xF));
    let v = (((mantissa << 3) + 0x84) << exponent) - 0x84;
    (if b & 0x80 != 0 { -v } else { v }) as i16
}

fn ms_adpcm(body: &[u8], f: &Format) -> Result<Vec<i16>> {
    const ADAPT: [i32; 16] = [
        230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
    ];
    let ch = f.channels;
    if ch > 2 || f.align < 7 * ch {
        return Err(Error::malformed("WAV", 0, "bad MS ADPCM block"));
    }
    let mut out = Vec::new();
    for block in body.chunks(f.align) {
        if block.len() < 7 * ch {
            break;
        }
        let word = |at: usize| i32::from(u16_at(block, at) as i16);
        let mut state: Vec<(i32, i32, i32, i32, i32)> = (0..ch)
            .map(|c| {
                let (c1, c2) = f.coefs[usize::from(block[c]).min(f.coefs.len() - 1)];
                let at = |k: usize| word(ch + 2 * (k * ch + c));
                // delta, last sample, the one before, coefficients
                (at(0), at(1), at(2), c1, c2)
            })
            .collect();
        for s in &state {
            out.push(s.2 as i16);
        }
        for s in &state {
            out.push(s.1 as i16);
        }
        let mut c = 0;
        for &byte in &block[7 * ch..] {
            for nibble in [byte >> 4, byte & 0xF] {
                let s = &mut state[c];
                let signed = i32::from(nibble) - if nibble & 8 != 0 { 16 } else { 0 };
                let predicted = (s.1 * s.3 + s.2 * s.4) >> 8;
                let v = (predicted + signed.wrapping_mul(s.0)).clamp(-32768, 32767);
                s.2 = s.1;
                s.1 = v;
                s.0 = ((ADAPT[usize::from(nibble)] * s.0) >> 8).clamp(16, 1 << 20);
                out.push(v as i16);
                c = (c + 1) % ch;
            }
        }
    }
    Ok(out)
}

fn ima_adpcm(body: &[u8], f: &Format) -> Result<Vec<i16>> {
    const INDEX: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];
    const STEPS: [i32; 89] = [
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60,
        66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371,
        408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878,
        2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845,
        8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086,
        29794, 32767,
    ];
    let ch = f.channels;
    if f.align < 4 * ch {
        return Err(Error::malformed("WAV", 0, "bad IMA ADPCM block"));
    }
    let mut out = Vec::new();
    for block in body.chunks(f.align) {
        if block.len() < 4 * ch {
            break;
        }
        // Channels take turns of 4 bytes, 8 samples each.
        let turns = (block.len() - 4 * ch) / (4 * ch);
        let mut samples = 1 + turns * 8;
        if f.block_samples > 0 {
            samples = samples.min(f.block_samples);
        }
        let start = out.len();
        out.resize(start + samples * ch, 0i16);
        for c in 0..ch {
            let mut v = i32::from(u16_at(block, 4 * c) as i16);
            let mut index = i32::from(block[4 * c + 2]).min(88);
            out[start + c] = v as i16;
            for n in 1..samples {
                let k = n - 1;
                let byte = block[4 * ch + (k / 8) * 4 * ch + 4 * c + (k % 8) / 2];
                let nibble = if k % 2 == 0 { byte & 0xF } else { byte >> 4 };
                let step = STEPS[index as usize];
                let mut d = step >> 3;
                for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
                    if nibble & bit != 0 {
                        d += part;
                    }
                }
                v = (if nibble & 8 != 0 { v - d } else { v + d }).clamp(-32768, 32767);
                index = (index + INDEX[usize::from(nibble & 7)]).clamp(0, 88);
                out[start + n * ch + c] = v as i16;
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- FLAC, Ogg, MP3

/// `LOOPSTART` with `LOOPLENGTH` or `LOOPEND`, the tags of game music.
fn tag_loop<'a>(
    tags: impl Iterator<Item = (&'a str, &'a str)>,
    frames: usize,
) -> Option<(usize, usize)> {
    let (mut start, mut length, mut end) = (None, None, None);
    for (name, value) in tags {
        let value = value.trim().parse::<usize>().ok();
        match name.to_ascii_uppercase().as_str() {
            "LOOPSTART" | "LOOP_START" => start = value,
            "LOOPLENGTH" | "LOOP_LENGTH" => length = value,
            "LOOPEND" | "LOOP_END" => end = value,
            _ => {}
        }
    }
    let start = start?;
    let end = end
        .or_else(|| length.map(|n| start.saturating_add(n)))
        .unwrap_or(frames);
    checked_loop((start, end), frames)
}

fn read_flac(data: &[u8]) -> Result<SoundFile> {
    let mut reader = claxon::FlacReader::new(data).map_err(|e| bad("FLAC", e))?;
    let info = reader.streaminfo();
    let (channels, bits) = (info.channels as usize, info.bits_per_sample);
    if !(4..=32).contains(&bits) {
        return Err(bad("FLAC", format!("{bits} bits per sample")));
    }
    let mut out = Vec::new();
    let mut blocks = reader.blocks();
    let mut buffer = Vec::new();
    while let Some(block) = blocks
        .read_next_or_eof(std::mem::take(&mut buffer))
        .map_err(|e| bad("FLAC", e))?
    {
        if out.len() + (block.duration() * block.channels()) as usize > MAX_SAMPLES {
            return Err(bad("FLAC", "the sound is too long"));
        }
        for i in 0..block.duration() {
            for c in 0..block.channels() {
                out.push(high16(block.sample(c, i), bits));
            }
        }
        buffer = block.into_buffer();
    }
    let mut sound = finish(
        channels,
        info.sample_rate,
        out,
        format!("FLAC, {bits} bits"),
    )?;
    sound.loop_points = tag_loop(reader.tags(), sound.pcm.frames());
    Ok(sound)
}

/// Ogg Vorbis; `None` for another codec in an Ogg file (Opus, FLAC).
fn read_ogg(data: &[u8]) -> Result<Option<SoundFile>> {
    // The first packet names the codec; it is in the first page.
    let first = &data[..data.len().min(256)];
    if !first.windows(7).any(|w| w == b"\x01vorbis") {
        return Ok(None);
    }
    let mut reader = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(data))
        .map_err(|e| bad("Ogg Vorbis", e))?;
    let channels = usize::from(reader.ident_hdr.audio_channels);
    let rate = reader.ident_hdr.audio_sample_rate;
    let serial = reader.stream_serial();
    let mut out: Vec<i16> = Vec::new();
    while let Some(packet) = reader
        .read_dec_packet_itl()
        .map_err(|e| bad("Ogg Vorbis", e))?
    {
        // A chained stream may have another format: the first one is taken.
        if reader.stream_serial() != serial {
            break;
        }
        if out.len() + packet.len() > MAX_SAMPLES {
            return Err(bad("Ogg Vorbis", "the sound is too long"));
        }
        out.extend_from_slice(&packet);
    }
    let mut sound = finish(channels, rate, out, "Ogg Vorbis".to_owned())?;
    let frames = sound.pcm.frames();
    sound.loop_points = tag_loop(
        reader
            .comment_hdr
            .comment_list
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str())),
        frames,
    );
    Ok(Some(sound))
}

fn is_mp3(data: &[u8]) -> bool {
    data.starts_with(b"ID3") || nanomp3::detect(&data[..data.len().min(64 << 10)])
}

fn read_mp3(data: &[u8]) -> Result<SoundFile> {
    let decoded = nanomp3::decode_all::<i16>(data);
    if decoded.samples.is_empty() {
        return Err(bad("MP3", "no frames of sound in the file"));
    }
    if decoded.format_changed {
        return Err(bad(
            "MP3",
            "the sample rate or the channels change inside the file: save it again as one sound",
        ));
    }
    finish(
        match decoded.channels {
            Some(nanomp3::Channels::Mono) => 1,
            _ => 2,
        },
        decoded.sample_rate,
        decoded.samples,
        "MP3".to_owned(),
    )
}

// ---------------------------------------------------------------- .snu

fn is_snu(data: &[u8]) -> bool {
    matches!(data.first(), Some(1 | 3)) && data.len() > 0x20 && Sample::parse_snu(data).is_ok()
}

/// A sound of the game, as `audio` exports it.
fn read_snu(data: &[u8]) -> Result<SoundFile> {
    let sample = Sample::parse_snu(data)?;
    let samples = sample.decode()?;
    let mut sound = finish(
        usize::from(sample.header.channels),
        sample.header.sample_rate,
        samples,
        "SNU".to_owned(),
    )?;
    sound.loop_points = sample
        .header
        .loop_start
        .map(|start| (start as usize, sound.pcm.frames()));
    Ok(sound)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(tag: u16, channels: u16, rate: u32, bits: u16, body: &[u8], more: &[u8]) -> Vec<u8> {
        let align = channels * bits.div_ceil(8);
        let mut out = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        out.extend(tag.to_le_bytes());
        out.extend(channels.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend((rate * u32::from(align)).to_le_bytes());
        out.extend(align.to_le_bytes());
        out.extend(bits.to_le_bytes());
        out.extend(b"data");
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out.extend(more);
        out
    }

    fn read(data: &[u8]) -> SoundFile {
        decode(data).unwrap().expect("a known format")
    }

    /// The share of the energy at 1 kHz, by a Goertzel sum.
    fn tone_share(sound: &SoundFile) -> f64 {
        let x = sound.pcm.channel(0);
        // The middle: codecs blur the ends.
        let x = &x[x.len() / 4..x.len() * 3 / 4];
        let w = 2.0 * std::f64::consts::PI * 1000.0 / f64::from(sound.pcm.sample_rate);
        let (mut re, mut im, mut all) = (0.0, 0.0, 0.0);
        for (i, &v) in x.iter().enumerate() {
            let v = f64::from(v);
            re += v * (w * i as f64).cos();
            im += v * (w * i as f64).sin();
            all += v * v;
        }
        2.0 * (re * re + im * im) / (all * x.len() as f64)
    }

    #[test]
    fn integers_and_floats_of_every_width() {
        let eight = read(&wave(1, 1, 8000, 8, &[0, 128, 255], &[]));
        assert_eq!(eight.pcm.samples, [-32768, 0, 127 << 8]);
        let b24 = read(&wave(1, 1, 8000, 24, &[0, 0, 0x40, 0xFF, 0xFF, 0x7F], &[]));
        assert_eq!(b24.pcm.samples, [0x4000, 0x7FFF]);
        assert_eq!(b24.format, "WAV, 24 bits");
        let b32 = read(&wave(1, 1, 8000, 32, &i32::MIN.to_le_bytes(), &[]));
        assert_eq!(b32.pcm.samples, [-32768]);
        let floats: Vec<u8> = [0.5f32, -1.0, 2.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let f = read(&wave(3, 1, 8000, 32, &floats, &[]));
        assert_eq!(
            (f.pcm.samples.as_slice(), f.clipped),
            ([16384, -32767, 32767].as_slice(), 1)
        );
        let f = read(&wave(3, 1, 8000, 64, &0.5f64.to_le_bytes(), &[]));
        assert_eq!(f.pcm.samples, [16384]);
        // Half a frame at the end is dropped; an unknown codec is named.
        let odd = read(&wave(1, 2, 8000, 16, &[1, 0, 2, 0, 3, 0], &[]));
        assert_eq!(odd.pcm.frames(), 1);
        let error = decode(&wave(0x161, 2, 8000, 16, &[0; 8], &[])).unwrap_err();
        assert!(error.to_string().contains("0x161"), "{error}");
        assert_eq!(decode(b"GIF89a and more bytes than twelve").unwrap(), None);
    }

    #[test]
    fn the_loop_of_the_sampler_chunk() {
        let mut smpl = b"smpl\x3c\0\0\0".to_vec();
        for v in [0u32, 0, 0, 60, 0, 0, 0, 1, 0, 0, 0, 10, 49, 0, 0] {
            smpl.extend(v.to_le_bytes());
        }
        let sound = read(&wave(1, 1, 8000, 16, &[0; 200], &smpl));
        assert_eq!(sound.loop_points, Some((10, 50)));
        // A loop past the end is cut to the sound.
        let sound = read(&wave(1, 1, 8000, 16, &[0; 40], &smpl));
        assert_eq!(sound.loop_points, Some((10, 20)));
        let sound = read(&wave(1, 1, 8000, 16, &[0; 10], &smpl));
        assert_eq!(sound.loop_points, None);
    }

    /// Files of ffmpeg: 0.25 s of 1 kHz.
    #[test]
    fn compressed_files() {
        for (data, format, channels, rate) in [
            (
                &include_bytes!("../../tests/data/sound/tone24.flac")[..],
                "FLAC, 24 bits",
                2,
                44_100,
            ),
            (
                include_bytes!("../../tests/data/sound/tone.ogg"),
                "Ogg Vorbis",
                2,
                44_100,
            ),
            (
                include_bytes!("../../tests/data/sound/tone.mp3"),
                "MP3",
                1,
                44_100,
            ),
            (
                include_bytes!("../../tests/data/sound/tone_ms.wav"),
                "WAV, MS ADPCM",
                2,
                44_100,
            ),
            (
                include_bytes!("../../tests/data/sound/tone_ima.wav"),
                "WAV, IMA ADPCM",
                2,
                44_100,
            ),
            (
                include_bytes!("../../tests/data/sound/tone_alaw.wav"),
                "WAV, A-law",
                1,
                44_100,
            ),
            (
                include_bytes!("../../tests/data/sound/tone_mulaw.wav"),
                "WAV, µ-law",
                1,
                44_100,
            ),
        ] {
            let sound = read(data);
            assert_eq!(sound.format, format);
            assert_eq!(
                (sound.pcm.channels, sound.pcm.sample_rate),
                (channels, rate)
            );
            let frames = sound.pcm.frames();
            assert!(frames.abs_diff(11_025) < 1100, "{format}: {frames}");
            let share = tone_share(&sound);
            assert!(share > 0.98, "{format}: {share}");
            // A cut or damaged file is an error or a shorter sound.
            for n in (0..data.len()).step_by(data.len() / 40 + 1) {
                let _ = decode(&data[..n]);
                let mut broken = data.to_vec();
                broken[n] ^= 0xFF;
                let _ = decode(&broken);
            }
        }
        let flac = read(include_bytes!("../../tests/data/sound/tone24.flac"));
        assert_eq!(flac.loop_points, Some((2205, 6615)));
        let ogg = read(include_bytes!("../../tests/data/sound/tone.ogg"));
        assert_eq!(ogg.loop_points, Some((2205, 6615)));
        // Opus is another codec in the same container.
        let opus = include_bytes!("../../tests/data/sound/tone.opus");
        assert_eq!(decode(opus).unwrap(), None);
    }
}
