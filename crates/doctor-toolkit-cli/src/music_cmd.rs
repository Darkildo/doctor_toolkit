//! `level-sound` and `music`: sounds of levels, music and radio.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level_sound::{self, LevelSound, PlayWhen};
use doctor_toolkit::music::{self, ListKind, MusicAdd, MusicChange, MusicReplace};
use doctor_toolkit::sound_import::Source;
use doctor_toolkit::workspace::Workspace;

use crate::sound_cmd::describe;
use crate::sound_options::{SoundArgs, print_notes};
use crate::workspace_cmd::{self, EditMode};

fn three(text: &str) -> Result<[f32; 3], String> {
    let parts: Vec<f32> = text
        .split([',', ' '])
        .filter(|p| !p.is_empty())
        .map(|p| p.parse::<f32>().map_err(|e| format!("`{p}`: {e}")))
        .collect::<Result<_, _>>()?;
    parts
        .try_into()
        .map_err(|_| "give three numbers: X,Y,Z".to_owned())
}

#[derive(Args)]
pub struct LevelSoundArgs {
    pub game_dir: PathBuf,
    /// The stream whose objects the sound joins (`gf2/queens/local/…/zone4`)
    pub stream: String,
    /// Name of the sound: lower-case letters, digits and `_`
    pub name: String,
    /// The recording: WAV, FLAC, Ogg Vorbis, MP3, AIFF, or any format ffmpeg
    /// reads; without it NAME is a sound the game has
    pub input: Option<PathBuf>,
    /// Where it is heard from, X,Y,Z (Y is up)
    #[arg(long, value_name = "X,Y,Z", value_parser = three, allow_hyphen_values = true)]
    pub at: [f32; 3],
    /// Play it while the player is in a box of these sizes around the place
    /// [default: from the start of the level]
    #[arg(long, value_name = "X,Y,Z", value_parser = three, conflicts_with = "on")]
    pub zone: Option<[f32; 3]>,
    /// Play it on this message of the level
    #[arg(long, value_name = "MESSAGE")]
    pub on: Option<String>,
    /// Stop it on this message
    #[arg(long, value_name = "MESSAGE", requires = "on")]
    pub off: Option<String>,
    /// Stream it from the archives, not from the memory of a bank: for music
    /// and long recordings
    #[arg(long)]
    pub streamed: bool,
    /// Distance at which it is no longer heard, metres
    #[arg(long)]
    pub distance: Option<f32>,
    /// Volume, 0 to 1
    #[arg(long)]
    pub volume: Option<f32>,
    /// The bank that gets the sound, as a resource key [default: the common
    /// bank, loaded with every level]
    #[arg(long)]
    pub bank: Option<String>,
    /// The sound of the bank whose settings the new one has
    #[arg(long)]
    pub like: Option<String>,
    /// `none`, `whole`, `file` (the loop the file marks) or, for a streamed
    /// sound, the second the loop starts at
    #[arg(long = "loop", value_name = "none|whole|file|SECONDS")]
    pub looped: Option<String>,
    #[command(flatten)]
    pub sound: SoundArgs,
    #[command(flatten)]
    pub mode: EditMode,
}

/// `level-sound`.
pub fn level_sound(args: &LevelSoundArgs) -> Result<()> {
    let (game, index) =
        crate::level_cmd::open_index_with(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let when = match (&args.zone, &args.on) {
        (Some(size), _) => PlayWhen::Zone { size: *size },
        (None, Some(play)) => PlayWhen::Message {
            play: play.clone(),
            stop: args.off.clone(),
        },
        (None, None) => PlayWhen::Always,
    };
    let spec = LevelSound {
        stream: args.stream.clone(),
        name: args.name.clone(),
        file: args.input.clone(),
        streamed: args.streamed,
        position: args.at,
        when,
        bank: args.bank.clone(),
        like: args.like.clone(),
        distance: args.distance,
        volume: args.volume,
        sound: args.sound.options(args.looped.as_deref(), None, None),
    };
    let guids = crate::level_cmd::all_guids(&game, &index);
    let done = level_sound::add(&game, &index, &mut ws, &spec, &|g| guids.contains(g))?;
    out!("{}", done.label);
    out!("sound {} in {}", done.sound, done.bank);
    for o in &done.objects {
        out!("{}:{}  {}  {}", done.group, o.object, o.class, o.guid);
    }
    print_notes(&done.notes);
    for warning in &done.warnings {
        eprintln!("note: {warning}");
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, done.streams)
}

#[derive(Args)]
pub struct MusicArgs {
    pub game_dir: PathBuf,
    /// Only lists whose name contains this text, or that have this recording
    pub filter: Option<String>,
    /// Replace this recording with INPUT; the lengths in the scripts follow
    #[arg(long, value_name = "NAME", requires = "input", conflicts_with_all = ["add_to", "remove_from", "add_station"])]
    pub replace: Option<String>,
    /// Add a recording to this list (its name as `music` prints it): with
    /// --input a new one under --name, else --name is one of the game
    #[arg(long, value_name = "LIST", requires = "name", conflicts_with_all = ["remove_from", "add_station"])]
    pub add_to: Option<String>,
    /// Take the recording --name out of this list
    #[arg(
        long,
        value_name = "LIST",
        requires = "name",
        conflicts_with = "add_station"
    )]
    pub remove_from: Option<String>,
    /// Add a radio station to a city (`cuba`, `mia`, `queens`) that plays
    /// the recordings --songs
    #[arg(long, value_name = "CITY", requires = "songs")]
    pub add_station: Option<String>,
    /// Recordings of the new station, by name
    #[arg(long, value_delimiter = ',', value_name = "NAME")]
    pub songs: Vec<String>,
    /// The sound file: WAV, FLAC, Ogg Vorbis, MP3, AIFF, or any format ffmpeg
    /// reads
    #[arg(long, value_name = "FILE")]
    pub input: Option<PathBuf>,
    /// Name of the recording
    #[arg(long)]
    pub name: Option<String>,
    /// With --add-to: place in the list, from 1 [default: the end]
    #[arg(long, requires = "add_to")]
    pub place: Option<usize>,
    /// With --add-to: volume, 1 is as recorded
    #[arg(long, requires = "add_to")]
    pub volume: Option<f64>,
    /// With --replace, for music of fights: where it may change,
    /// milliseconds from its start
    #[arg(long, value_delimiter = ',', value_name = "MS", requires = "replace")]
    pub markers: Vec<u32>,
    /// `none`, `whole`, `file` or the second the loop starts at
    #[arg(long = "loop", value_name = "none|whole|file|SECONDS")]
    pub looped: Option<String>,
    /// Print the lists as JSON
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub sound: SoundArgs,
    #[command(flatten)]
    pub mode: EditMode,
}

/// `music`.
pub fn music(args: &MusicArgs) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let sound = args.sound.options(args.looped.as_deref(), None, None);
    let source = args
        .input
        .as_ref()
        .map(|path| Source::read(path, &sound))
        .transpose()?;
    let editing = args.replace.is_some()
        || args.add_to.is_some()
        || args.remove_from.is_some()
        || args.add_station.is_some();
    if !editing {
        if args.input.is_some() || args.name.is_some() {
            bail!("say what to do with the recording: --replace, --add-to or --remove-from");
        }
        return list(&game, args);
    }
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let name = args.name.clone().unwrap_or_default();
    let done = if let (Some(track), Some(source)) = (&args.replace, &source) {
        music::replace(
            &game,
            &mut ws,
            source,
            &MusicReplace {
                track: track.clone(),
                markers: args.markers.clone(),
                sound,
            },
        )?
    } else if let Some(list) = &args.add_to {
        music::add(
            &game,
            &mut ws,
            source.as_ref(),
            &MusicAdd {
                list: list.clone(),
                name,
                place: args.place,
                volume: args.volume,
                sound,
            },
        )?
    } else if let Some(list) = &args.remove_from {
        music::remove(&game, &mut ws, list, &name)?
    } else {
        let city = args.add_station.as_deref().unwrap_or_default();
        music::add_station(&game, &mut ws, city, &args.songs)?
    };
    print_change(&done);
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, done.streams)
}

fn print_change(done: &MusicChange) {
    out!("{}", done.label);
    if let Some(entry) = &done.entry {
        out!("file {entry}");
    }
    if let Some(sound) = &done.sound {
        out!("{}", describe(sound));
    }
    for list in &done.lists {
        out!("  {list}");
    }
    print_notes(&done.notes);
    for warning in &done.warnings {
        eprintln!("note: {warning}");
    }
}

fn list(game: &GameInstance, args: &MusicArgs) -> Result<()> {
    let ws = Workspace::for_game(game, args.mode.workspace_dir.as_deref())?;
    let mut library = music::library(game, &ws)?;
    if let Some(filter) = &args.filter {
        let filter = filter.to_lowercase();
        library.lists.retain(|l| {
            l.id.to_lowercase().contains(&filter)
                || l.tracks
                    .iter()
                    .any(|t| t.name.to_lowercase().contains(&filter))
        });
        library.cues.retain(|c| {
            c.id.to_lowercase().contains(&filter) || c.name.to_lowercase().contains(&filter)
        });
    }
    if args.json {
        out!("{}", serde_json::to_string_pretty(&library)?);
        return Ok(());
    }
    for l in &library.lists {
        let mut what = match l.kind {
            ListKind::Radio => "radio",
            ListKind::Ads => "radio, advertisements",
            ListKind::News => "radio, news",
            ListKind::Dj => "radio, the DJ",
            ListKind::Venue => "buildings",
            ListKind::Underscore => "fights",
            ListKind::Other => "other",
        }
        .to_owned();
        if let Some(n) = l.station {
            what.push_str(&format!(", station {n}"));
        }
        if let Some(call) = &l.call {
            what.push_str(&format!(" {call}"));
        }
        if let Some(part) = &l.part {
            what.push_str(&format!(", {part}"));
        }
        out!("{}  ({what})", l.id);
        for t in &l.tracks {
            let volume = t.volume.map_or(String::new(), |v| format!("  volume {v}"));
            out!(
                "    {:<32} {:>7.1} s{volume}",
                t.name,
                f64::from(t.ms) / 1000.0
            );
        }
    }
    for c in &library.cues {
        let markers = c.markers.map_or(String::new(), |(n, ms)| {
            format!("  {n} marks, {:.1} s", f64::from(ms) / 1000.0)
        });
        out!("{}  {}{markers}", c.id, c.name);
    }
    out!(
        "{} list(s), {} cue(s)",
        library.lists.len(),
        library.cues.len()
    );
    Ok(())
}
