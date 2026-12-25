//! Sound import commands: `sound-encode`, `sound-import`, `viv-list`.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Args;

use doctor_toolkit::container::big::{BigArchive, find_archives, normalize_name};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::audio::Sample;
use doctor_toolkit::resource::audio_encode::{SampleSpec, build_inline, build_snu, quality};
use doctor_toolkit::sound_import::{SoundReport, Source, Target, import_sound, prepare};

use crate::sound_options::{SoundArgs, print_notes};
use crate::workspace_cmd::{self, EditMode};

#[derive(Args)]
pub struct EncodeArgs {
    /// Input sound: WAV, FLAC, Ogg Vorbis, MP3, AIFF, or any format ffmpeg
    /// reads (when it is installed)
    pub input: PathBuf,
    /// Output: `.snu` (streamed, as in the `.viv` archives) or `.snr` (SNR
    /// header with its SNS blocks, as in `sbk` banks)
    #[arg(short, long)]
    pub output: PathBuf,
    /// Take channels and rate of this `.snu` file; the new sound loops as a
    /// whole when this one loops, unless `--loop` says otherwise
    #[arg(long, conflicts_with_all = ["rate", "channels"])]
    pub like: Option<PathBuf>,
    /// Sample rate [default: the input's, at most 48000]
    #[arg(long)]
    pub rate: Option<u32>,
    /// Channels [default: the input's]
    #[arg(long)]
    pub channels: Option<u8>,
    /// Loop the whole sound; `--loop=SECONDS` loops from that second on (what
    /// is before is heard once), `--loop=file` takes the loop the file marks,
    /// `--loop=none` plays once
    #[arg(
        long = "loop",
        value_name = "none|whole|file|SECONDS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "whole"
    )]
    pub looped: Option<String>,
    #[command(flatten)]
    pub sound: SoundArgs,
}

#[derive(Args)]
pub struct ImportArgs {
    pub game_dir: PathBuf,
    /// Sound to replace: a bank sound as `<sbk key>#<sound>` (for example
    /// `gf2/frontend:sbk:6d4bafbd#12`, the number as in `audio` file names),
    /// or a streamed file of the `.viv` archives
    /// (`audiostreams\e_screen\title_screen_01.exa.snu`, `/` works too)
    pub target: String,
    /// New sound: WAV, FLAC, Ogg Vorbis, MP3, AIFF, or any format ffmpeg
    /// reads; converted to the channels and sample rate of the sound it
    /// replaces
    pub input: PathBuf,
    /// What loops: `none`, `whole`, `file` (the loop the file marks) or the
    /// second the loop starts at (streamed sounds only; what is before is
    /// heard once) [default: the whole sound, or the marked loop, when the old
    /// one loops]
    #[arg(long = "loop", value_name = "none|whole|file|SECONDS")]
    pub looped: Option<String>,
    /// Sample rate [default: that of the old sound]
    #[arg(long)]
    pub rate: Option<u32>,
    /// Channels [default: those of the old sound]
    #[arg(long)]
    pub channels: Option<u8>,
    #[command(flatten)]
    pub sound: SoundArgs,
    #[command(flatten)]
    pub mode: EditMode,
}

#[derive(Args)]
pub struct VivListArgs {
    pub game_dir: PathBuf,
    /// Only entries whose name contains this text
    pub filter: Option<String>,
}

/// `32000 Hz, 2 channel(s), 12.30 s, looped from 1.50 s, -16.2 LUFS`.
pub fn describe(report: &SoundReport) -> String {
    let mut out = format!(
        "{} Hz, {} channel(s), {:.2} s",
        report.sample_rate, report.channels, report.seconds
    );
    if let Some(old) = report.old_seconds {
        out.push_str(&format!(" (was {old:.2} s)"));
    }
    match report.loop_start {
        None => {}
        Some(0.0) => out.push_str(", looped"),
        Some(s) => out.push_str(&format!(", looped from {s:.2} s")),
    }
    if let Some(l) = report.loudness {
        out.push_str(&format!(", {l:.1} LUFS"));
        if let Some(old) = report.old_loudness {
            out.push_str(&format!(" (was {old:.1})"));
        }
    }
    out
}

/// `sound-encode`.
pub fn encode(args: &EncodeArgs) -> Result<()> {
    let options = args
        .sound
        .options(args.looped.as_deref(), args.rate, args.channels);
    let source = Source::read(&args.input, &options)?;
    let snr = args
        .output
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("snr"));
    let kind = u8::from(!snr);
    let template = args
        .like
        .as_ref()
        .map(|path| fs::read(path).with_context(|| path.display().to_string()))
        .transpose()?;
    let old = template
        .as_ref()
        .map(|data| {
            let sample = Sample::parse_snu(data)?;
            let samples = sample.decode()?;
            anyhow::Ok((sample.header, samples))
        })
        .transpose()?;
    let pcm = &source.file.pcm;
    let target = match &old {
        Some((header, samples)) => Target {
            spec: SampleSpec {
                kind: if snr { 0 } else { header.kind },
                ..SampleSpec::like(header)
            },
            old: Some(samples),
        },
        None => Target {
            spec: SampleSpec {
                // The game plays 1, 2, 4 and 6 channels.
                channels: match pcm.channels {
                    1 => 1,
                    4 => 4,
                    6 => 6,
                    _ => 2,
                },
                sample_rate: pcm.sample_rate.min(48_000),
                kind,
                loop_start: None,
            },
            old: None,
        },
    };
    let prepared = prepare(&source, &target, &options)?;
    print_notes(&prepared.notes);
    let data = if snr {
        build_inline(&prepared.pcm, &prepared.spec)?
    } else {
        build_snu(&prepared.pcm, &prepared.spec, template.as_deref())?
    };
    let decoded = if snr {
        Sample::parse_inline(&data, 0)?.decode()?
    } else {
        Sample::parse_snu(&data)?.decode()?
    };
    let q = quality(&prepared.pcm.samples, &decoded);
    fs::write(&args.output, &data)?;
    out!(
        "{}: {}, {} bytes; round trip SNR {:.1} dB",
        args.output.display(),
        describe(&prepared.report),
        data.len(),
        q.snr_db
    );
    Ok(())
}

/// `sound-import`.
pub fn import(args: &ImportArgs) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let options = args
        .sound
        .options(args.looped.as_deref(), args.rate, args.channels);
    let source = Source::read(&args.input, &options)?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let done = import_sound(&game, &mut ws, &args.target, &source, &options)?;
    out!("{}: {}", done.target, describe(&done.sound));
    print_notes(&done.notes);
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, vec![done.stream])
}

/// `viv-list`.
pub fn viv_list(args: &VivListArgs) -> Result<()> {
    let filter = args.filter.as_deref().map(normalize_name);
    let mut count = 0usize;
    for path in find_archives(&args.game_dir)? {
        let archive = BigArchive::open(&path)?;
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        for entry in &archive.entries {
            if filter
                .as_ref()
                .is_some_and(|f| !normalize_name(&entry.name).contains(f))
            {
                continue;
            }
            out!(
                "{file}  {:>10}  {:>9}  {}",
                entry.offset,
                entry.size,
                entry.name
            );
            count += 1;
        }
    }
    out!("{count} entr(ies)");
    Ok(())
}
