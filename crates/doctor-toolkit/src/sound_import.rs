//! From a sound file to a sound of the game: what part of the file is
//! taken, its loop, its loudness, the pairs of channels, and what the game
//! cannot do with it.
//!
//! [`prepare`] is the one place where a recording is made ready: the
//! command line, the MCP server, the editor and the operations that make new
//! sounds, music and voice lines all give it a file ([`Source`]) and
//! [`SoundOptions`], and show the [`Prepared::notes`].

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::game::GameInstance;
use crate::import::file::FileTarget;
use crate::resource::audio::{Sample, SnrHeader, parse_sbk};
use crate::resource::audio_dsp::{self as dsp, Planes};
use crate::resource::audio_encode::{
    LoopChoice, MAX_SAMPLE_RATE, SampleSpec, build_inline, build_snu, replace_sbk_sound,
};
use crate::resource::audio_input::SoundFile;
use crate::resource::video::import::read_sound_file;
use crate::resource::video::input::Pcm;
use crate::sound_edit::load_bank;
use crate::workspace::{FileKey, ResourceKey, Workspace};
use crate::{Error, Result};

/// Peak of a sound after `normalize`, dBFS.
const TOP: f64 = -1.0;
/// A sound of a bank stays in memory with the level: longer ones belong in
/// the archives.
const LONG_BANK_SECONDS: f64 = 30.0;
/// Rate of every streamed sound of the game.
pub const STREAM_RATE: u32 = 32_000;

fn invalid<T>(text: impl Into<String>) -> Result<T> {
    Err(Error::InvalidArgument(text.into()))
}

/// How loud the new sound becomes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Normalize {
    /// Peaks at -1 dBFS.
    Peak,
    /// As loud as the sound it replaces.
    Like,
    /// This integrated loudness, LUFS.
    Loudness(f64),
}

impl std::str::FromStr for Normalize {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "peak" => Ok(Self::Peak),
            "like" => Ok(Self::Like),
            other => other
                .parse()
                .ok()
                .filter(|v: &f64| (-70.0..=0.0).contains(v))
                .map(Self::Loudness)
                .ok_or_else(|| {
                    format!(
                        "`{text}`: give `peak`, `like` (as loud as the sound it replaces) or a \
                         loudness in LUFS, -70 to 0 (`-16`)"
                    )
                }),
        }
    }
}

/// What goes into the pairs of a sound of four or six channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PairMode {
    /// As the sound it replaces has them: the second pair is the small
    /// loudspeaker of a radio, or the same as the first.
    #[default]
    Auto,
    /// Every pair the same.
    Same,
    /// The second pair as a small loudspeaker of a radio gives it.
    Radio,
    /// Only the first pair; the others are silent.
    First,
}

impl std::str::FromStr for PairMode {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "same" => Ok(Self::Same),
            "radio" => Ok(Self::Radio),
            "first" => Ok(Self::First),
            _ => Err(format!("`{text}`: give auto, same, radio or first")),
        }
    }
}

/// How a sound file becomes a sound of the game. Every time is in seconds
/// of the file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct SoundOptions {
    /// Take the file from this second.
    pub start: Option<f64>,
    /// Take the file up to this second.
    pub end: Option<f64>,
    /// Cut the silence (below -60 dB) at both ends.
    pub trim_silence: bool,
    /// Louder or quieter, dB.
    pub gain: Option<f64>,
    /// Loudness: `peak` (peaks at -1 dB), `like` (as loud as the sound it
    /// replaces), a loudness in LUFS (`-16`) or `none`.
    pub normalize: Option<String>,
    /// Fade in, seconds.
    pub fade_in: Option<f64>,
    /// Fade out, seconds.
    pub fade_out: Option<f64>,
    /// What loops: `like` (all of it when the sound it replaces loops),
    /// `none`, `whole`, `file` (the loop the file marks) or the second the
    /// loop starts at; what is before is heard once (streamed sounds only).
    #[serde(rename = "loop")]
    pub looped: Option<String>,
    /// The second the loop ends at: the sound ends there.
    pub loop_end: Option<f64>,
    /// Blend the end of the loop into its start over this many seconds, so
    /// that the seam is not heard.
    pub crossfade: Option<f64>,
    /// Pairs of a sound of four or six channels: `auto`, `same`, `radio`
    /// (the second pair as a small loudspeaker) or `first`.
    pub pairs: Option<String>,
    /// Recordings of the second and third pair (absolute paths).
    pub pair_files: Vec<PathBuf>,
    /// Sample rate [default: that of the sound it replaces].
    pub rate: Option<u32>,
    /// Channels [default: those of the sound it replaces].
    pub channels: Option<u8>,
}

impl SoundOptions {
    pub fn loop_choice(&self) -> Result<LoopChoice> {
        match &self.looped {
            None => Ok(LoopChoice::Like),
            Some(text) => text.parse().map_err(Error::InvalidArgument),
        }
    }

    fn normalize(&self) -> Result<Option<Normalize>> {
        self.normalize
            .as_deref()
            .filter(|t| !t.trim().eq_ignore_ascii_case("none"))
            .map(|t| t.parse().map_err(Error::InvalidArgument))
            .transpose()
    }

    pub fn pair_mode(&self) -> Result<PairMode> {
        self.pairs.as_deref().map_or(Ok(PairMode::Auto), |t| {
            t.parse().map_err(Error::InvalidArgument)
        })
    }
}

/// Something to know about a sound that was made ready. The text in
/// English is its `Display`; [`Note::id`] and [`Note::values`] are for a
/// translation.
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    /// The file is louder than full scale.
    SourceClipped(usize),
    /// Samples cut after the gain.
    Clipped(usize),
    /// The loudness asked for would cut the peaks: dB less was given.
    LessGain(f64),
    /// Nothing but silence.
    Silent,
    /// Much louder (positive) or quieter than the sound it replaces, dB.
    LoudnessDiffers(f64),
    /// The file has sound above this frequency, the game's sound cannot.
    HighsLost(u32),
    /// Every pair has the same sound.
    PairsSame(u8),
    /// The second pair was made for the small loudspeaker of the radio.
    PairsRadio,
    /// Channels of the file mixed down to those of the sound.
    MixedDown(u16, u8),
    /// The sound it replaces loops, the new one does not.
    LoopLost,
    /// The new sound loops, the one it replaces does not: who plays it may
    /// never stop it.
    LoopNew,
    /// The loop marked in the file, seconds.
    FileLoop(f64, f64),
    /// The file marks a loop that is not used.
    FileLoopUnused(f64, f64),
    /// The end and the start of the loop do not meet.
    Seam,
    /// A long sound of a bank: seconds and kilobytes that stay in memory.
    LongInBank(f64, usize),
    /// A rate no sound of this kind has in the game.
    UnusualRate(u32),
}

impl Note {
    pub fn id(&self) -> &'static str {
        match self {
            Self::SourceClipped(_) => "source_clipped",
            Self::Clipped(_) => "clipped",
            Self::LessGain(_) => "less_gain",
            Self::Silent => "silent",
            Self::LoudnessDiffers(d) if *d > 0.0 => "louder",
            Self::LoudnessDiffers(_) => "quieter",
            Self::HighsLost(_) => "highs_lost",
            Self::PairsSame(_) => "pairs_same",
            Self::PairsRadio => "pairs_radio",
            Self::MixedDown(..) => "mixed_down",
            Self::LoopLost => "loop_lost",
            Self::LoopNew => "loop_new",
            Self::FileLoop(..) => "file_loop",
            Self::FileLoopUnused(..) => "file_loop_unused",
            Self::Seam => "seam",
            Self::LongInBank(..) => "long_in_bank",
            Self::UnusualRate(_) => "unusual_rate",
        }
    }

    /// The numbers of the note, as text, by the names `a` and `b`.
    pub fn values(&self) -> [String; 2] {
        let (a, b) = match *self {
            Self::SourceClipped(n) | Self::Clipped(n) => (n.to_string(), String::new()),
            Self::LessGain(d) => (format!("{d:.1}"), String::new()),
            Self::LoudnessDiffers(d) => (format!("{:.0}", d.abs()), String::new()),
            Self::HighsLost(f) | Self::UnusualRate(f) => (f.to_string(), String::new()),
            Self::PairsSame(n) => (n.to_string(), String::new()),
            Self::MixedDown(a, b) => (a.to_string(), b.to_string()),
            Self::FileLoop(a, b) | Self::FileLoopUnused(a, b) => {
                (format!("{a:.3}"), format!("{b:.3}"))
            }
            Self::LongInBank(a, b) => (format!("{a:.0}"), b.to_string()),
            _ => (String::new(), String::new()),
        };
        [a, b]
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b] = self.values();
        match self {
            Self::SourceClipped(_) => write!(
                f,
                "{a} sample(s) of the file are louder than full scale and were cut: save it quieter"
            ),
            Self::Clipped(_) => write!(
                f,
                "{a} sample(s) are too loud after the gain and were cut: give less gain"
            ),
            Self::LessGain(_) => write!(
                f,
                "the sound stays {a} dB below the loudness asked for: more would cut its peaks"
            ),
            Self::Silent => write!(f, "the sound is silent"),
            Self::LoudnessDiffers(_) => write!(
                f,
                "about {a} dB {} than the game's sound in its place (normalize `like` makes them equal)",
                if self.id() == "louder" {
                    "louder"
                } else {
                    "quieter"
                }
            ),
            Self::HighsLost(_) => write!(
                f,
                "the game's sound holds nothing above {a} Hz, the file does: it will be duller"
            ),
            Self::PairsSame(_) => write!(
                f,
                "the sound has {a} channels, pairs of left and right that scripts of the game \
                 fade separately; every pair got the same recording"
            ),
            Self::PairsRadio => write!(
                f,
                "the second pair of channels is what the game plays as the small loudspeaker of \
                 the radio: it was made from the recording (mono, 400 to 3200 Hz)"
            ),
            Self::MixedDown(..) => write!(f, "{a} channels of the file were mixed down to {b}"),
            Self::LoopLost => write!(
                f,
                "the sound it replaces loops, this one plays once: there will be silence after it"
            ),
            Self::LoopNew => write!(
                f,
                "this one loops, the sound it replaces does not: it may never stop"
            ),
            Self::FileLoop(..) => write!(f, "the loop marked in the file is used: {a} to {b} s"),
            Self::FileLoopUnused(..) => write!(
                f,
                "the file marks a loop from {a} to {b} s that is not used (loop `file` takes it)"
            ),
            Self::Seam => write!(
                f,
                "the end of the loop does not meet its start: a click may be heard at the seam \
                 (`crossfade` of 0.05 s hides it)"
            ),
            Self::LongInBank(..) => write!(
                f,
                "{a} s in a bank: {b} KB stay in memory with the level; long sounds of the game \
                 are streamed from the archives"
            ),
            Self::UnusualRate(_) => {
                write!(f, "{a} Hz: every streamed sound of the game has 32000 Hz")
            }
        }
    }
}

impl Serialize for Note {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// A decoded sound file with what [`SoundOptions`] name besides it.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub file: SoundFile,
    /// The second and third pair of channels.
    pub pairs: Vec<Pcm>,
}

impl Source {
    /// Reads the file at `path` and the files of the other pairs.
    pub fn read(path: &Path, options: &SoundOptions) -> Result<Self> {
        let read = |path: &Path| -> Result<SoundFile> {
            let file = read_sound_file(path)
                .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))?;
            if file.pcm.frames() == 0 {
                return invalid(format!("{} holds no audio", path.display()));
            }
            Ok(file)
        };
        Ok(Self {
            file: read(path)?,
            pairs: options
                .pair_files
                .iter()
                .map(|p| read(p).map(|f| f.pcm))
                .collect::<Result<_>>()?,
        })
    }

    /// A recording that is already in memory.
    pub fn of_pcm(pcm: Pcm) -> Self {
        Self {
            file: SoundFile {
                pcm,
                format: "PCM".to_owned(),
                loop_points: None,
                clipped: 0,
            },
            pairs: Vec::new(),
        }
    }
}

/// The sound a new one replaces or takes its format from.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    /// Channels, rate, kind and loop.
    pub spec: SampleSpec,
    /// Its samples (channels interleaved), to compare the loudness; `None`
    /// when nothing is replaced.
    pub old: Option<&'a [i16]>,
}

impl Target<'_> {
    /// A new streamed sound.
    pub fn stream(channels: u8) -> Self {
        Self {
            spec: SampleSpec {
                channels,
                sample_rate: STREAM_RATE,
                kind: 1,
                loop_start: None,
            },
            old: None,
        }
    }
}

/// A sound ready to be written.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub pcm: Pcm,
    pub spec: SampleSpec,
    /// What to tell the user.
    pub notes: Vec<Note>,
    pub report: SoundReport,
}

/// What became of the file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SoundReport {
    /// The file: `FLAC, 24 bits`.
    pub format: String,
    pub source_channels: u16,
    pub source_rate: u32,
    pub source_seconds: f64,
    pub channels: u8,
    pub sample_rate: u32,
    pub seconds: f64,
    /// Second the loop starts at; the loop ends with the sound.
    pub loop_start: Option<f64>,
    /// Gain given, dB.
    pub gain_db: f64,
    /// Integrated loudness, LUFS; `None` for silence.
    pub loudness: Option<f64>,
    /// Loudness of the sound it replaces.
    pub old_loudness: Option<f64>,
    pub old_seconds: Option<f64>,
    pub peak_db: f64,
}

/// The channels of a file for a sound of `to` channels: mono goes to all of
/// them, more than two are mixed down to left and right (the 5.1 order of
/// WAV: front, centre, bass, surround), a sound of pairs gets left and right
/// in its first pair.
fn first_channels(planes: Planes, to: usize) -> Planes {
    let from = planes.len();
    if from == to {
        return planes;
    }
    let n = planes[0].len();
    let sum = |parts: &[(usize, f32)]| -> Vec<f32> {
        let total: f32 = parts.iter().map(|p| p.1).sum();
        (0..n)
            .map(|i| parts.iter().map(|&(c, g)| planes[c][i] * g).sum::<f32>() / total)
            .collect()
    };
    if to == 1 {
        return vec![sum(&(0..from).map(|c| (c, 1.0)).collect::<Vec<_>>())];
    }
    match from {
        1 => vec![planes[0].clone(), planes[0].clone()],
        2 => planes,
        6 => vec![
            sum(&[(0, 1.0), (2, 0.707), (4, 0.707)]),
            sum(&[(1, 1.0), (2, 0.707), (5, 0.707)]),
        ],
        _ => {
            let side = |s: usize| (s..from).step_by(2).map(|c| (c, 1.0)).collect::<Vec<_>>();
            vec![sum(&side(0)), sum(&side(1))]
        }
    }
}

/// Seconds as a sample number, inside the sound.
fn at(seconds: f64, rate: u32, what: &str) -> Result<usize> {
    if !seconds.is_finite() || seconds < 0.0 {
        return invalid(format!("{what}: give a number of seconds from 0"));
    }
    Ok((seconds * f64::from(rate)).round() as usize)
}

/// Makes a recording ready for the place of `target`.
pub fn prepare(source: &Source, target: &Target, options: &SoundOptions) -> Result<Prepared> {
    let file = &source.file;
    let frames = file.pcm.frames();
    if frames == 0 || file.pcm.sample_rate == 0 {
        return invalid("the sound is empty");
    }
    let mut notes = Vec::new();
    if file.clipped > 0 {
        notes.push(Note::SourceClipped(file.clipped));
    }
    let channels = options.channels.unwrap_or(target.spec.channels);
    let rate = options.rate.unwrap_or(target.spec.sample_rate);
    if channels == 0 || channels > 6 || channels == 3 || channels == 5 {
        return invalid(format!("{channels} channels: give 1, 2, 4 or 6"));
    }
    if !(4000..=48_000).contains(&rate) || rate > MAX_SAMPLE_RATE {
        return invalid(format!("{rate} Hz: give a rate from 4000 to 48000"));
    }
    let from_rate = file.pcm.sample_rate;
    let mut planes = dsp::planes_of(&file.pcm.samples, file.pcm.channels as usize);

    // The part that is taken.
    let mut start = at(options.start.unwrap_or(0.0), from_rate, "start")?;
    let mut end = match options.end {
        Some(end) => at(end, from_rate, "end")?.min(frames),
        None => frames,
    };
    if options.trim_silence && start < end {
        let quiet = dsp::db_gain(-60.0) as f32;
        let loud = |i: &usize| planes.iter().any(|p| p[*i].abs() > quiet);
        if let (Some(first), Some(last)) = ((start..end).find(loud), (start..end).rev().find(loud))
        {
            (start, end) = (first, last + 1);
        }
    }

    // The loop, in samples of the file.
    let old_loops = target.spec.loop_start.is_some();
    let seconds = |samples: usize| samples as f64 / f64::from(from_rate);
    let choice = options.loop_choice()?;
    let mut loop_at = match choice {
        LoopChoice::None => None,
        LoopChoice::Whole => Some(start),
        LoopChoice::From(second) => Some(at(second, from_rate, "loop")?),
        LoopChoice::File => match file.loop_points {
            Some((a, b)) => {
                end = end.min(b);
                Some(a)
            }
            None => {
                return invalid(
                    "the file marks no loop (a `smpl` chunk of WAV, LOOPSTART and LOOPLENGTH of \
                     FLAC and Ogg): give the second the loop starts at",
                );
            }
        },
        LoopChoice::Like if !old_loops => None,
        LoopChoice::Like => match file.loop_points {
            // A bank cannot play an introduction: the whole sound loops.
            Some((a, b)) if a <= start || target.spec.kind != 0 => {
                notes.push(Note::FileLoop(seconds(a), seconds(b)));
                end = end.min(b);
                Some(a)
            }
            _ => Some(start),
        },
    };
    if loop_at.is_none()
        && let Some((a, b)) = file.loop_points
    {
        notes.push(Note::FileLoopUnused(seconds(a), seconds(b)));
    }
    if let Some(stop) = options.loop_end {
        if loop_at.is_none() {
            return invalid("the sound does not loop: `loop_end` needs a loop");
        }
        end = end.min(at(stop, from_rate, "loop_end")?);
    }
    if start >= end {
        return invalid(format!(
            "nothing is left of the sound: from {:.3} to {:.3} s of {:.3} s",
            seconds(start),
            seconds(end),
            seconds(frames)
        ));
    }
    if let Some(a) = &mut loop_at {
        if *a >= end {
            return invalid(format!(
                "the loop starts at {:.3} s, the sound ends at {:.3} s",
                seconds(*a),
                seconds(end)
            ));
        }
        *a = a.saturating_sub(start);
        if *a > 0 && target.spec.kind == 0 {
            return invalid(
                "a sound of a bank loops as a whole: only streamed sounds have a part before the \
                 loop",
            );
        }
    }
    for p in &mut planes {
        p.truncate(end);
        p.drain(..start);
    }

    // Channels and rate.
    let pairs = usize::from(channels) / 2;
    let whole_layout = file.pcm.channels == u16::from(channels);
    if source.pairs.len() + 1 > pairs.max(1) {
        return invalid(format!(
            "the sound has {channels} channel(s): there is no place for {} more pair(s)",
            source.pairs.len()
        ));
    }
    if whole_layout && channels > 2 && !source.pairs.is_empty() {
        return invalid(format!(
            "the file already has all {channels} channels: files of single pairs are for a \
             stereo file"
        ));
    }
    let first = if whole_layout {
        channels
    } else {
        channels.min(2)
    };
    if u16::from(first) < file.pcm.channels {
        notes.push(Note::MixedDown(file.pcm.channels, first));
    }
    if from_rate > rate {
        // Whether the file has anything where the new rate has nothing.
        let mut highs = planes[0].clone();
        for q in [0.541, 1.307] {
            dsp::Biquad::high_pass(f64::from(from_rate), f64::from(rate) / 2.0, q).run(&mut highs);
        }
        let share = dsp::energy(&highs) / dsp::energy(&planes[0]).max(1e-12);
        if share > 1e-3 {
            notes.push(Note::HighsLost(rate / 2));
        }
    }
    let mut planes: Planes = first_channels(planes, usize::from(first))
        .iter()
        .map(|p| dsp::resample(p, from_rate, rate))
        .collect();
    let scale =
        |samples: usize| (samples as f64 * f64::from(rate) / f64::from(from_rate)).round() as usize;
    let mut loop_start = loop_at.map(scale);
    if planes[0].is_empty() || loop_start.is_some_and(|s| s >= planes[0].len()) {
        return invalid("the sound is too short");
    }

    // The seam of the loop.
    if let Some(at_sample) = &mut loop_start {
        if let Some(seconds) = options.crossfade.filter(|&s| s > 0.0) {
            crossfade(&mut planes, at_sample, at(seconds, rate, "crossfade")?)?;
        } else if seam(&planes, *at_sample) {
            notes.push(Note::Seam);
        }
    } else if options.crossfade.is_some() {
        return invalid("the sound does not loop: `crossfade` needs a loop");
    }

    // The other pairs.
    if first == 2 && channels > 2 {
        let n = planes[0].len();
        for pcm in &source.pairs {
            let planes_of_pair = dsp::planes_of(&pcm.samples, pcm.channels as usize);
            for p in first_channels(planes_of_pair, 2) {
                let from = scale_seconds(start, from_rate, pcm.sample_rate).min(p.len());
                let mut p = dsp::resample(&p[from..], pcm.sample_rate, rate);
                p.resize(n, 0.0);
                planes.push(p);
            }
        }
        let radio = match options.pair_mode()? {
            PairMode::Radio => true,
            PairMode::Auto => old_is_radio(target),
            _ => false,
        };
        let silent = options.pair_mode()? == PairMode::First;
        let missing = usize::from(channels) - planes.len();
        if missing > 0 && !silent && !radio {
            notes.push(Note::PairsSame(channels));
        }
        while planes.len() < usize::from(channels) {
            if silent {
                planes.push(vec![0.0; n]);
            } else if radio && planes.len() == 2 {
                let small = dsp::small_speaker(&planes[..2], rate);
                planes.push(small.clone());
                planes.push(small);
                notes.push(Note::PairsRadio);
            } else {
                planes.push(planes[planes.len() % 2].clone());
            }
        }
    }

    // Loudness, of the first pair: it is what is heard.
    let heard = usize::from(channels).min(2);
    let n = planes[0].len();
    let old = target.old.filter(|o| !o.is_empty()).map(|o| {
        let mut p = dsp::planes_of(o, usize::from(target.spec.channels));
        p.truncate(2);
        p
    });
    let old_loudness = old
        .as_ref()
        .and_then(|p| dsp::loudness(p, target.spec.sample_rate));
    // A mono sound is as loud as itself in both ears.
    let both = |p: &[Vec<f32>], l: f64| if p.len() == 1 { l + 3.01 } else { l };
    let old_loudness = old_loudness.map(|l| both(old.as_deref().unwrap_or_default(), l));
    let own = dsp::loudness(&planes[..heard], rate).map(|l| both(&planes[..heard], l));
    let peak = dsp::peak(&planes);
    let mut gain = options.gain.unwrap_or(0.0);
    if !gain.is_finite() || gain.abs() > 60.0 {
        return invalid("gain: give -60 to 60 dB");
    }
    match (options.normalize()?, own) {
        (None, _) | (_, None) => {}
        (Some(Normalize::Peak), _) => gain += TOP - dsp::gain_db(peak),
        (Some(wanted), Some(own)) => {
            let wanted = match wanted {
                Normalize::Loudness(l) => l,
                _ => old_loudness.ok_or_else(|| {
                    Error::InvalidArgument(
                        "normalize `like` needs a sound that is replaced: give `peak` or a \
                         loudness (`-16`)"
                            .into(),
                    )
                })?,
            };
            let need = wanted - own + gain;
            gain = need.min((TOP - dsp::gain_db(peak)).max(0.0));
            if need - gain > 0.5 {
                notes.push(Note::LessGain(need - gain));
            }
        }
    }
    let factor = dsp::db_gain(gain) as f32;
    let fades = [
        at(options.fade_in.unwrap_or(0.0), rate, "fade_in")?.min(n),
        at(options.fade_out.unwrap_or(0.0), rate, "fade_out")?.min(n),
    ];
    if loop_start.is_some() && fades[1] > 0 {
        return invalid("a looped sound has no end to fade out: use `crossfade` for the seam");
    }
    for p in &mut planes {
        for v in p.iter_mut() {
            *v *= factor;
        }
        for (i, v) in p.iter_mut().take(fades[0]).enumerate() {
            *v *= i as f32 / fades[0] as f32;
        }
        for (i, v) in p.iter_mut().rev().take(fades[1]).enumerate() {
            *v *= i as f32 / fades[1] as f32;
        }
    }
    let (samples, clipped) = dsp::interleave(&planes);
    if clipped > 0 {
        notes.push(Note::Clipped(clipped));
    }

    // What the game will make of it.
    let loudness = own.map(|l| l + gain);
    match (loudness, old_loudness) {
        (None, _) => notes.push(Note::Silent),
        (Some(new), Some(old)) if options.normalize.is_none() && (new - old).abs() >= 6.0 => {
            notes.push(Note::LoudnessDiffers(new - old));
        }
        _ => {}
    }
    if target.old.is_some() {
        match (old_loops, loop_start.is_some()) {
            (true, false) => notes.push(Note::LoopLost),
            (false, true) => notes.push(Note::LoopNew),
            _ => {}
        }
    }
    let length = n as f64 / f64::from(rate);
    if target.spec.kind == 0 && length > LONG_BANK_SECONDS {
        let bytes = n.div_ceil(128) * 0x4C * usize::from(channels);
        notes.push(Note::LongInBank(length, bytes / 1024));
    }
    if target.spec.kind != 0 && rate != STREAM_RATE {
        notes.push(Note::UnusualRate(rate));
    }
    Ok(Prepared {
        pcm: Pcm {
            channels: u16::from(channels),
            sample_rate: rate,
            samples,
        },
        spec: SampleSpec {
            channels,
            sample_rate: rate,
            kind: target.spec.kind,
            loop_start: loop_start.map(|s| s as u32),
        },
        notes,
        report: SoundReport {
            format: file.format.clone(),
            source_channels: file.pcm.channels,
            source_rate: from_rate,
            source_seconds: seconds(frames),
            channels,
            sample_rate: rate,
            seconds: length,
            loop_start: loop_start.map(|s| s as f64 / f64::from(rate)),
            gain_db: gain,
            loudness,
            old_loudness,
            old_seconds: target.old.map(|o| {
                o.len() as f64
                    / f64::from(target.spec.channels.max(1))
                    / f64::from(target.spec.sample_rate.max(1))
            }),
            peak_db: dsp::gain_db(peak) + gain,
        },
    })
}

fn scale_seconds(samples: usize, from: u32, to: u32) -> usize {
    (samples as f64 * f64::from(to) / f64::from(from.max(1))).round() as usize
}

/// Whether the second pair of the old sound is the small loudspeaker.
fn old_is_radio(target: &Target) -> bool {
    let Some(old) = target.old else { return false };
    if target.spec.channels != 4 {
        return false;
    }
    let mut planes = dsp::planes_of(old, 4);
    // Half a minute from the middle tells.
    let rate = target.spec.sample_rate as usize;
    let n = planes[0].len();
    let from = (n / 2).saturating_sub(15 * rate);
    for p in &mut planes {
        p.truncate((from + 30 * rate).min(n));
        p.drain(..from);
    }
    dsp::is_small_speaker(&planes[0], &planes[2], target.spec.sample_rate)
}

/// Blends the last `length` samples into what comes before the loop: the
/// introduction when it is long enough, else the start of the loop itself,
/// which gets shorter by as much.
fn crossfade(planes: &mut Planes, start: &mut usize, length: usize) -> Result<()> {
    let n = planes[0].len();
    let looped = n - *start;
    if length == 0 {
        return Ok(());
    }
    if length * 2 > looped {
        return invalid(format!(
            "the crossfade is longer than half of the loop ({looped} samples)"
        ));
    }
    // Equal power: the two parts are different sound.
    let blend = |k: usize| {
        let t = (k as f32 + 0.5) / length as f32 * std::f32::consts::FRAC_PI_2;
        (t.cos(), t.sin())
    };
    if *start >= length {
        // The end of the loop turns into what leads to its start.
        for p in planes.iter_mut() {
            for k in 0..length {
                let (out, into) = blend(k);
                p[n - length + k] = p[n - length + k] * out + p[*start - length + k] * into;
            }
        }
    } else {
        // The start of the loop is the end fading into it.
        for p in planes.iter_mut() {
            for k in 0..length {
                let (out, into) = blend(k);
                p[*start + k] = p[n - length + k] * out + p[*start + k] * into;
            }
            p.truncate(n - length);
        }
    }
    Ok(())
}

/// Whether the sound jumps where the loop starts over: a step much larger
/// than the steps around it.
fn seam(planes: &Planes, start: usize) -> bool {
    planes.iter().any(|p| {
        let n = p.len();
        if n - start < 64 {
            return false;
        }
        let step = |a: f32, b: f32| (a - b).abs();
        let around = (n - 32..n - 1)
            .chain(start..start + 31)
            .map(|i| step(p[i], p[i + 1]))
            .fold(0f32, f32::max);
        let jump = step(p[n - 1], p[start]);
        jump > 0.02 && jump > 3.0 * around
    })
}

// ---------------------------------------------------------------- operations

/// Where an imported sound went.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Imported {
    /// The stream or [`crate::workspace::FILES`], for `apply`.
    pub stream: String,
    /// What was replaced: the entry of the archives or `<bank>#<sound>`.
    pub target: String,
    /// Label of the operation.
    pub label: String,
    #[serde(flatten)]
    pub sound: SoundReport,
    pub notes: Vec<Note>,
}

/// Replaces a sound of a bank (`<sbk key>#<number>`) or a file of the
/// archives with a recording: one undoable operation.
pub fn import_sound(
    game: &GameInstance,
    ws: &mut Workspace,
    target: &str,
    source: &Source,
    options: &SoundOptions,
) -> Result<Imported> {
    if let Some((bank, number)) = target.trim().rsplit_once('#') {
        let key: ResourceKey = bank.trim().parse()?;
        let number = sound_number(target, number)?;
        let at = bank_target(game, ws, &key)?;
        let data = at.current(game, ws)?;
        let (new, prepared) = import_into_bank(&data, number, source, options)?;
        let label = format!(
            "Import sound {number} of {} ({:.2} s)",
            key.stream, prepared.report.seconds
        );
        at.record(game, ws, new, &label)?;
        return Ok(Imported {
            stream: key.stream.clone(),
            target: format!("{key}#{number}"),
            label,
            sound: prepared.report,
            notes: prepared.notes,
        });
    }
    let key = FileKey::archive_entry(target.trim());
    let original = ws.current_file(game, &key)?;
    let (data, prepared) = like_snu(&original, source, options)?;
    let label = format!("Import sound {}", key.name());
    ws.set_file(game, &key, data, &label)?;
    Ok(Imported {
        stream: crate::workspace::FILES.to_owned(),
        target: key.name().to_owned(),
        label,
        sound: prepared.report,
        notes: prepared.notes,
    })
}

/// What [`import_sound`] would write, without writing it: the sound to listen
/// to, its report and notes.
pub fn check_sound(
    game: &GameInstance,
    ws: &Workspace,
    target: &str,
    source: &Source,
    options: &SoundOptions,
) -> Result<Prepared> {
    if let Some((bank, number)) = target.trim().rsplit_once('#') {
        let key: ResourceKey = bank.trim().parse()?;
        let number = sound_number(target, number)?;
        let data = bank_target(game, ws, &key)?.current(game, ws)?;
        return Ok(import_into_bank(&data, number, source, options)?.1);
    }
    let original = ws.current_file(game, &FileKey::archive_entry(target.trim()))?;
    Ok(like_snu(&original, source, options)?.1)
}

fn sound_number(target: &str, number: &str) -> Result<u32> {
    number.trim().parse().map_err(|_| {
        Error::InvalidArgument(format!("{target}: give the number of the sound after `#`"))
    })
}

/// The bank `key`: of the game, or added by the workspace.
fn bank_target(game: &GameInstance, ws: &Workspace, key: &ResourceKey) -> Result<FileTarget> {
    if ws.change(key).is_some_and(|c| c.is_added()) {
        return Ok(FileTarget::Added(key.clone()));
    }
    let at = load_bank(game, ws, key)?;
    FileTarget::game(game, at.stream, at.resource)
}

/// The bank `data` with sound `number` replaced; nothing is recorded.
pub fn import_into_bank(
    data: &[u8],
    number: u32,
    source: &Source,
    options: &SoundOptions,
) -> Result<(Vec<u8>, Prepared)> {
    let sounds = parse_sbk(data)?;
    let Some(position) = sounds.iter().position(|s| s.index == number) else {
        return invalid(format!(
            "the bank has no sound {number} (it has {} sounds, from 0)",
            sounds.len()
        ));
    };
    let sample = &sounds[position].sample;
    let old = sample.decode()?;
    let target = Target {
        spec: SampleSpec::like(&sample.header),
        old: Some(&old),
    };
    let prepared = prepare(source, &target, options)?;
    let encoded = build_inline(&prepared.pcm, &prepared.spec)?;
    Ok((replace_sbk_sound(data, position, &encoded)?, prepared))
}

/// A `.snu` in the place of `original`: its metadata (subtitles) stay.
pub fn like_snu(
    original: &[u8],
    source: &Source,
    options: &SoundOptions,
) -> Result<(Vec<u8>, Prepared)> {
    let sample = Sample::parse_snu(original)?;
    let old = sample.decode()?;
    let target = Target {
        spec: SampleSpec::like(&sample.header),
        old: Some(&old),
    };
    let prepared = prepare(source, &target, options)?;
    let data = build_snu(&prepared.pcm, &prepared.spec, Some(original))?;
    Ok((data, prepared))
}

/// A sound for a bank in the format of the one with `header`.
pub fn new_bank_sound(
    header: &SnrHeader,
    source: &Source,
    options: &SoundOptions,
) -> Result<(Vec<u8>, Prepared)> {
    let target = Target {
        spec: SampleSpec {
            kind: 0,
            ..SampleSpec::like(header)
        },
        old: None,
    };
    let prepared = prepare(source, &target, options)?;
    let data = build_inline(&prepared.pcm, &prepared.spec)?;
    Ok((data, prepared))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, channels: u16, frequency: f64, amplitude: f64, seconds: f64) -> Pcm {
        let n = (seconds * f64::from(rate)).round() as usize;
        let mut samples = Vec::new();
        for i in 0..n {
            let t = i as f64 / f64::from(rate);
            let v = amplitude * (2.0 * std::f64::consts::PI * frequency * t).sin();
            for _ in 0..channels {
                samples.push((v * 32767.0) as i16);
            }
        }
        Pcm {
            channels,
            sample_rate: rate,
            samples,
        }
    }

    fn target(channels: u8, kind: u8, looped: bool, old: Option<&[i16]>) -> Target<'_> {
        Target {
            spec: SampleSpec {
                channels,
                sample_rate: 32_000,
                kind,
                loop_start: looped.then_some(0),
            },
            old,
        }
    }

    fn options(set: impl FnOnce(&mut SoundOptions)) -> SoundOptions {
        let mut o = SoundOptions::default();
        set(&mut o);
        o
    }

    fn ids(p: &Prepared) -> Vec<&'static str> {
        p.notes.iter().map(Note::id).collect()
    }

    #[test]
    fn part_of_the_file_with_an_introduction_and_a_loop() {
        let source = Source::of_pcm(sine(44_100, 1, 1000.0, 0.5, 10.0));
        let o = options(|o| {
            o.start = Some(1.0);
            o.looped = Some("3".into());
            o.loop_end = Some(8.0);
        });
        let p = prepare(&source, &target(2, 1, false, None), &o).unwrap();
        assert_eq!((p.pcm.channels, p.pcm.sample_rate), (2, 32_000));
        assert!((p.report.seconds - 7.0).abs() < 1e-3);
        assert_eq!(p.spec.loop_start, Some(64_000));
        // 1 kHz has whole periods in the loop: no seam.
        assert!(!ids(&p).contains(&"seam"), "{:?}", p.notes);
        // A bank has no introduction; a loop must be in the sound.
        assert!(prepare(&source, &target(1, 0, false, None), &o).is_err());
        for (from, to) in [("9", 8.0), ("0.5", 0.7)] {
            let o = options(|o| {
                o.start = Some(1.0);
                o.looped = Some(from.into());
                o.loop_end = Some(to);
            });
            assert!(prepare(&source, &target(1, 1, false, None), &o).is_err());
        }
        // An end of the loop without a loop is a mistake, not a cut.
        let o = options(|o| o.loop_end = Some(2.0));
        assert!(prepare(&source, &target(1, 1, false, None), &o).is_err());
    }

    #[test]
    fn the_loop_of_the_file_and_the_seam() {
        let mut source = Source::of_pcm(sine(32_000, 1, 440.0, 0.5, 2.0));
        source.file.loop_points = Some((16_000, 40_013));
        // The old sound loops: the marked loop is taken.
        let old = sine(32_000, 1, 300.0, 0.5, 1.0).samples;
        let looped = target(1, 1, true, Some(&old));
        let p = prepare(&source, &looped, &SoundOptions::default()).unwrap();
        assert_eq!(p.spec.loop_start, Some(16_000));
        assert_eq!(p.pcm.frames(), 40_013);
        assert_eq!(ids(&p), ["file_loop", "seam"]);
        // A bank loops the whole of it.
        let bank = target(1, 0, true, Some(&old));
        let p = prepare(&source, &bank, &SoundOptions::default()).unwrap();
        assert_eq!((p.spec.loop_start, p.pcm.frames()), (Some(0), 64_000));
        // The old one does not loop: the mark is only mentioned.
        let once = target(1, 1, false, Some(&old));
        let p = prepare(&source, &once, &SoundOptions::default()).unwrap();
        assert_eq!(
            (p.spec.loop_start, ids(&p)),
            (None, vec!["file_loop_unused"])
        );
        let o = options(|o| o.looped = Some("file".into()));
        let p = prepare(&source, &once, &o).unwrap();
        assert_eq!(p.spec.loop_start, Some(16_000));
        assert!(ids(&p).contains(&"loop_new"));
        source.file.loop_points = None;
        assert!(prepare(&source, &once, &o).is_err());
        let o = options(|o| o.looped = Some("none".into()));
        let p = prepare(&source, &looped, &o).unwrap();
        assert_eq!(ids(&p), ["loop_lost"]);

        // A crossfade closes the seam, with an introduction and without.
        for (from, frames) in [("0.5", 40_013), ("0", 38_413)] {
            let o = options(|o| {
                o.looped = Some(from.into());
                o.loop_end = Some(40_013.0 / 32_000.0);
                o.crossfade = Some(0.05);
            });
            let p = prepare(&source, &once, &o).unwrap();
            assert_eq!(p.pcm.frames(), frames);
            let start = p.spec.loop_start.unwrap() as usize;
            let jump = i32::from(p.pcm.samples[frames - 1]) - i32::from(p.pcm.samples[start]);
            assert!(jump.abs() < 2500, "{from}: {jump}");
            assert!(!ids(&p).contains(&"seam"));
        }
        let o = options(|o| {
            o.looped = Some("whole".into());
            o.crossfade = Some(1.5);
        });
        assert!(prepare(&source, &once, &o).is_err());
    }

    #[test]
    fn loudness_follows_the_wish_and_never_cuts_the_peaks() {
        let source = Source::of_pcm(sine(32_000, 1, 1000.0, 0.05, 2.0));
        let old = sine(32_000, 1, 1000.0, 0.5, 2.0).samples;
        let t = target(1, 1, false, Some(&old));
        let plain = prepare(&source, &t, &SoundOptions::default()).unwrap();
        assert_eq!(ids(&plain), ["quieter"]);
        let like = prepare(&source, &t, &options(|o| o.normalize = Some("like".into()))).unwrap();
        assert!((like.report.gain_db - 20.0).abs() < 0.1);
        assert!(like.notes.is_empty());
        let peak = prepare(&source, &t, &options(|o| o.normalize = Some("peak".into()))).unwrap();
        assert!((peak.report.peak_db + 1.0).abs() < 0.05);
        let loud = prepare(&source, &t, &options(|o| o.normalize = Some("0".into()))).unwrap();
        assert_eq!(ids(&loud), ["less_gain"]);
        let most = loud.pcm.samples.iter().map(|v| v.unsigned_abs()).max();
        assert!(most.unwrap() < 32_000);
        let cut = prepare(&source, &t, &options(|o| o.gain = Some(40.0))).unwrap();
        assert!(ids(&cut).contains(&"clipped"));
        // Without an old sound there is nothing to be like.
        let new = target(1, 1, false, None);
        assert!(
            prepare(
                &source,
                &new,
                &options(|o| o.normalize = Some("like".into()))
            )
            .is_err()
        );
        assert!(
            prepare(
                &source,
                &new,
                &options(|o| o.normalize = Some("loud".into()))
            )
            .is_err()
        );
        let silence = Source::of_pcm(Pcm {
            channels: 1,
            sample_rate: 32_000,
            samples: vec![0; 32_000],
        });
        assert_eq!(
            ids(&prepare(&silence, &t, &SoundOptions::default()).unwrap()),
            ["silent"]
        );
    }

    #[test]
    fn silence_fades_and_the_rate() {
        let mut pcm = sine(48_000, 1, 15_900.0, 0.5, 1.0);
        let mut samples = vec![0i16; 24_000];
        samples.append(&mut pcm.samples);
        samples.extend(vec![0i16; 48_000]);
        pcm.samples = samples;
        let source = Source::of_pcm(pcm);
        let o = options(|o| {
            o.trim_silence = true;
            o.rate = Some(22_050);
            o.fade_out = Some(0.1);
        });
        let p = prepare(&source, &target(1, 1, false, None), &o).unwrap();
        assert!(
            (p.report.seconds - 1.0).abs() < 0.01,
            "{}",
            p.report.seconds
        );
        assert_eq!(ids(&p), ["highs_lost", "unusual_rate"]);
        assert!(p.pcm.samples.last().unwrap().abs() < 100);
        for bad in [
            options(|o| o.rate = Some(96_000)),
            options(|o| o.channels = Some(3)),
            options(|o| o.start = Some(9.0)),
            options(|o| o.start = Some(-1.0)),
            options(|o| o.crossfade = Some(0.1)),
        ] {
            assert!(prepare(&source, &target(1, 1, false, None), &bad).is_err());
        }
    }

    #[test]
    fn pairs_of_channels() {
        // Two tones in the ears; an old song whose second pair is the radio.
        let mut stereo = sine(32_000, 2, 1000.0, 0.3, 2.0);
        let bass = sine(32_000, 1, 80.0, 0.3, 2.0).samples;
        for (i, b) in bass.iter().enumerate() {
            stereo.samples[2 * i] += b;
        }
        let source = Source::of_pcm(stereo.clone());
        let radio = options(|o| o.pairs = Some("radio".into()));
        let song = prepare(&source, &target(4, 1, false, None), &radio).unwrap();
        assert!(ids(&song).contains(&"pairs_radio"));
        assert_eq!(song.pcm.channel(0), stereo.channel(0));
        assert_eq!(song.pcm.channel(2), song.pcm.channel(3));
        let plain = SoundOptions::default();
        // `auto` finds the radio in the song that is replaced…
        let again = prepare(
            &source,
            &target(4, 1, false, Some(&song.pcm.samples)),
            &plain,
        )
        .unwrap();
        assert_eq!(again.pcm.samples, song.pcm.samples);
        // …and copies the pair where there is none.
        let same = prepare(&source, &target(4, 1, false, None), &plain).unwrap();
        assert_eq!(ids(&same), ["pairs_same"]);
        assert_eq!(same.pcm.channel(3), stereo.channel(1));
        let first = options(|o| o.pairs = Some("first".into()));
        let first = prepare(&source, &target(4, 1, false, None), &first).unwrap();
        assert!(first.pcm.channel(2).iter().all(|&v| v == 0));
        // A recording for the second pair; the third is made.
        let mut two = source.clone();
        two.pairs.push(sine(32_000, 1, 500.0, 0.2, 1.0));
        let six = prepare(&two, &target(6, 1, false, None), &plain).unwrap();
        assert_eq!(six.pcm.channel(4), stereo.channel(0));
        assert_eq!(six.pcm.channel(2)[..100], two.pairs[0].samples[..100]);
        assert_eq!(six.pcm.channel(2)[50_000], 0);
        assert!(prepare(&two, &target(2, 1, false, None), &plain).is_err());
        // More channels than the sound has.
        let quad = Source::of_pcm(song.pcm.clone());
        let down = prepare(&quad, &target(2, 1, false, None), &plain).unwrap();
        assert!(ids(&down).contains(&"mixed_down"));
    }
}
