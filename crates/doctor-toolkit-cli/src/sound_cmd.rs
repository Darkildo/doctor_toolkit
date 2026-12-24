//! Sound import commands: `sound-encode`, `sound-import`, `viv-list`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::container::big::{BigArchive, find_archives, normalize_name};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::audio::{Sample, parse_sbk};
use doctor_toolkit::resource::audio_encode::{
    LoopChoice, SampleSpec, build_inline, build_snu, channel_note, encode_like_with, fit_pcm,
    quality, replace_sbk_sound,
};
use doctor_toolkit::resource::video::import::read_audio_file;
use doctor_toolkit::resource::video::input::Pcm;
use doctor_toolkit::workspace::{FileKey, ResourceKey};

use crate::workspace_cmd::{self, EditMode};

#[derive(Args)]
pub struct EncodeArgs {
    /// Input sound: WAV, or any format ffmpeg reads (when it is installed)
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
    /// is before is heard once), `--loop=none` plays once
    #[arg(
        long = "loop",
        value_name = "none|whole|SECONDS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "whole"
    )]
    pub looped: Option<LoopChoice>,
}

#[derive(Args)]
pub struct ImportArgs {
    pub game_dir: PathBuf,
    /// Sound to replace: a bank sound as `<sbk key>#<sound>` (for example
    /// `gf2/frontend:sbk:6d4bafbd#12`, the number as in `audio` file names),
    /// or a streamed file of the `.viv` archives
    /// (`audiostreams\e_screen\title_screen_01.exa.snu`, `/` works too)
    pub target: String,
    /// New sound: WAV, or any format ffmpeg reads; converted to the channels
    /// and sample rate of the sound it replaces
    pub input: PathBuf,
    /// What loops: `none`, `whole` or the second the loop starts at (streamed
    /// sounds only; what is before is heard once) [default: the whole sound
    /// when the old one loops]
    #[arg(long = "loop", value_name = "none|whole|SECONDS")]
    pub looped: Option<LoopChoice>,
    #[command(flatten)]
    pub mode: EditMode,
}

#[derive(Args)]
pub struct VivListArgs {
    pub game_dir: PathBuf,
    /// Only entries whose name contains this text
    pub filter: Option<String>,
}

fn read_input(path: &Path) -> Result<Pcm> {
    let pcm = read_audio_file(path).with_context(|| format!("reading {}", path.display()))?;
    if pcm.frames() == 0 {
        bail!("{} holds no audio", path.display());
    }
    Ok(pcm)
}

/// `sound-encode`.
pub fn encode(args: &EncodeArgs) -> Result<()> {
    let pcm = read_input(&args.input)?;
    let snr = args
        .output
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("snr"));
    let (mut spec, template) = match &args.like {
        Some(path) => {
            let data = fs::read(path).with_context(|| path.display().to_string())?;
            let header = Sample::parse_snu(&data)?.header;
            let spec = SampleSpec {
                kind: if snr { 0 } else { header.kind },
                ..SampleSpec::like(&header)
            };
            (spec, Some(data))
        }
        None => {
            let channels = args.channels.unwrap_or(pcm.channels.min(64) as u8);
            let spec = SampleSpec {
                channels,
                sample_rate: args.rate.unwrap_or(pcm.sample_rate.min(48000)),
                kind: if snr { 0 } else { 1 },
                loop_start: None,
            };
            (spec, None)
        }
    };
    let fitted = fit_pcm(&pcm, spec.channels, spec.sample_rate);
    spec.loop_start = args
        .looped
        .unwrap_or_default()
        .start(&spec, fitted.frames())?;
    if let Some(note) = channel_note(pcm.channels, spec.channels) {
        eprintln!("note: {note}");
    }
    let data = if snr {
        build_inline(&fitted, &spec)?
    } else {
        build_snu(&fitted, &spec, template.as_deref())?
    };
    let decoded = if snr {
        Sample::parse_inline(&data, 0)?.decode()?
    } else {
        Sample::parse_snu(&data)?.decode()?
    };
    let q = quality(&fitted.samples, &decoded);
    fs::write(&args.output, &data)?;
    out!(
        "{}: {} Hz, {} channel(s), {:.2} s, {} bytes; round trip SNR {:.1} dB",
        args.output.display(),
        spec.sample_rate,
        spec.channels,
        fitted.frames() as f64 / spec.sample_rate as f64,
        data.len(),
        q.snr_db
    );
    Ok(())
}

/// `sound-import`.
pub fn import(args: &ImportArgs) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let pcm = read_input(&args.input)?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    if let Some((key, sound)) = args.target.rsplit_once('#') {
        let key: ResourceKey = key.parse()?;
        let sound: u32 = sound.parse().context("the sound number after `#`")?;
        let stream_index = game
            .find_stream(&key.stream)
            .with_context(|| format!("no stream {}", key.stream))?;
        let stream = doctor_toolkit::game::StreamFile::open(&game.streams()[stream_index].path)?;
        let index = key
            .find_in(stream.layout())
            .with_context(|| format!("{key} is not in its stream"))?;
        let bank = ws.current_data(&game, stream_index, index)?;
        let sounds = parse_sbk(&bank)?;
        let Some(position) = sounds.iter().position(|s| s.index == sound) else {
            bail!(
                "{key} has no sound {sound} (sounds {})",
                sounds
                    .iter()
                    .map(|s| s.index.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        };
        let old = sounds[position].sample.header;
        let (fitted, sample) = encode_like_with(&pcm, &old, args.looped.unwrap_or_default())?;
        let new_bank = replace_sbk_sound(&bank, position, &sample)?;
        let label = format!(
            "Import sound {sound} of {} ({:.2} s)",
            key.stream,
            fitted.frames() as f64 / old.sample_rate as f64
        );
        ws.set_resource(&game, stream_index, index, new_bank, &label)?;
        out!(
            "sound {sound}: {} Hz, {} channel(s), {:.2} s (was {:.2} s)",
            old.sample_rate,
            old.channels,
            fitted.frames() as f64 / old.sample_rate as f64,
            old.sample_count as f64 / old.sample_rate as f64
        );
        workspace_cmd::finish_edit(&game, &mut ws, &args.mode, vec![key.stream.clone()])
    } else {
        let key = FileKey::archive_entry(&args.target);
        let info = doctor_toolkit::sound::replace_archive_sound_with(
            &game,
            &mut ws,
            &args.target,
            &pcm,
            args.looped.unwrap_or_default(),
        )?;
        out!(
            "{}: {} Hz, {} channel(s), {:.2} s{}",
            key.name(),
            info.sample_rate,
            info.channels,
            info.seconds,
            match info.loop_start {
                None => String::new(),
                Some(0.0) => ", looped".to_owned(),
                Some(s) => format!(", looped from {s:.2} s"),
            }
        );
        if let Some(note) = channel_note(pcm.channels, info.channels) {
            out!("note: {note}");
        }
        workspace_cmd::finish_edit(
            &game,
            &mut ws,
            &args.mode,
            vec![doctor_toolkit::workspace::FILES.to_owned()],
        )
    }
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
