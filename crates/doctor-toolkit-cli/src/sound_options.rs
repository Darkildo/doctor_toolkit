//! Options of every command that takes a sound file: which part of it, how
//! loud, the loop and the pairs of channels.

use std::path::PathBuf;

use clap::Args;

use doctor_toolkit::sound_import::{Note, SoundOptions};

#[derive(Args, Default)]
pub struct SoundArgs {
    /// Take the file from this second
    #[arg(long, value_name = "SECONDS")]
    pub start: Option<f64>,
    /// Take the file up to this second
    #[arg(long, value_name = "SECONDS")]
    pub end: Option<f64>,
    /// Cut the silence (below -60 dB) at both ends
    #[arg(long)]
    pub trim_silence: bool,
    /// Louder or quieter, dB
    #[arg(long, value_name = "DB", allow_hyphen_values = true)]
    pub gain: Option<f64>,
    /// Loudness: `peak` (peaks at -1 dB), `like` (as loud as the sound it
    /// replaces), a loudness in LUFS (`-16`) or `none`
    #[arg(long, value_name = "peak|like|LUFS", allow_hyphen_values = true)]
    pub normalize: Option<String>,
    /// Fade in, seconds
    #[arg(long, value_name = "SECONDS")]
    pub fade_in: Option<f64>,
    /// Fade out, seconds
    #[arg(long, value_name = "SECONDS")]
    pub fade_out: Option<f64>,
    /// The second of the file the loop ends at (the sound ends there)
    #[arg(long, value_name = "SECONDS")]
    pub loop_end: Option<f64>,
    /// Blend the end of the loop into its start over this many seconds
    #[arg(long, value_name = "SECONDS")]
    pub crossfade: Option<f64>,
    /// Pairs of a sound of four or six channels: `auto` (as the sound it
    /// replaces), `same`, `radio` (the second pair as the small loudspeaker
    /// of a car radio) or `first` (the others silent)
    #[arg(long, value_name = "auto|same|radio|first")]
    pub pairs: Option<String>,
    /// Recording of the second pair of channels, and once more of the third
    #[arg(long, value_name = "FILE")]
    pub pair_file: Vec<PathBuf>,
}

impl SoundArgs {
    /// The options of the library; `looped`, `rate` and `channels` are options
    /// of the single commands.
    pub fn options(
        &self,
        looped: Option<&str>,
        rate: Option<u32>,
        channels: Option<u8>,
    ) -> SoundOptions {
        SoundOptions {
            start: self.start,
            end: self.end,
            trim_silence: self.trim_silence,
            gain: self.gain,
            normalize: self.normalize.clone(),
            fade_in: self.fade_in,
            fade_out: self.fade_out,
            looped: looped.map(str::to_owned),
            loop_end: self.loop_end,
            crossfade: self.crossfade,
            pairs: self.pairs.clone(),
            pair_files: self.pair_file.clone(),
            rate,
            channels,
        }
    }
}

pub fn print_notes(notes: &[Note]) {
    for note in notes {
        eprintln!("note: {note}");
    }
}
