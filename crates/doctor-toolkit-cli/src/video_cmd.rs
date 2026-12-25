//! Movie commands: `video-info`, `video-export`, `video-import`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::movie_subtitles;
use doctor_toolkit::resource::audio::wav;
use doctor_toolkit::resource::video::import::{self, AudioSource, Cut};
use doctor_toolkit::resource::video::source::Fit;
use doctor_toolkit::resource::video::{
    self, BuildOptions, Movie, MovieFrames, input, vp6::EncoderConfig,
};
use doctor_toolkit::workspace::Workspace;

#[derive(Args)]
pub struct InfoArgs {
    /// A `.vp6` file, or the game directory to list all movies
    pub path: PathBuf,
    /// Print JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct ExportArgs {
    /// A `.vp6` file, or a movie name with `--game`
    pub movie: String,
    /// Game directory (then `movie` is a name such as `mainmenu` or `en/load.vp6`)
    #[arg(long)]
    pub game: Option<PathBuf>,
    #[arg(short, long)]
    pub output: PathBuf,
    /// Write the audio track as WAV
    #[arg(long)]
    pub audio: bool,
    /// Write these frames as PNG (built-in VP6 decoder)
    #[arg(long, value_delimiter = ',')]
    pub frame: Vec<usize>,
    /// Write every key frame as PNG
    #[arg(long)]
    pub key_frames: bool,
    /// Write frames as YUV4MPEG2 (lossless 4:2:0) instead of PNG
    #[arg(long)]
    pub y4m: bool,
    /// Decode every frame with the built-in decoder into one YUV4MPEG2 file
    /// (`-` for standard output); prints the decoding speed
    #[arg(long, value_name = "FILE")]
    pub decode: Option<PathBuf>,
    /// Convert the whole movie with ffmpeg (if installed) to this file, e.g. `movie.mp4`
    #[arg(long)]
    pub ffmpeg: Option<PathBuf>,
    /// Write the subtitles as an SRT file for each language (needs `--game`)
    #[arg(long, requires = "game")]
    pub subtitles: bool,
}

#[derive(Args)]
pub struct ImportArgs {
    /// Game directory
    pub game_dir: PathBuf,
    /// Movie to replace: `mainmenu`, `common/mainmenu.vp6`, `movies/en/load.vp6`
    pub movie: String,
    /// New video: `.y4m`, `.avi` (Motion JPEG, no compression, VP6), a folder
    /// of numbered pictures (PNG, JPEG, BMP, TGA, WebP), another game movie
    /// `.vp6`, `.flv` with VP6; anything else (MP4, MKV) is converted with
    /// ffmpeg when it is installed. Its sound comes along
    #[arg(long)]
    pub video: Option<PathBuf>,
    /// New audio: WAV, FLAC, Ogg Vorbis, MP3, AIFF of any rate (converted to
    /// 48 kHz stereo EA-XA); other formats through ffmpeg
    #[arg(long, conflicts_with = "no_audio")]
    pub audio: Option<PathBuf>,
    /// Drop the audio track
    #[arg(long)]
    pub no_audio: bool,
    /// Keep the audio of the replaced movie although the new video has its own
    #[arg(long, conflicts_with_all = ["audio", "no_audio"])]
    pub keep_audio: bool,
    /// Take the video from this second
    #[arg(long, value_name = "SECONDS")]
    pub start: Option<f64>,
    /// Up to this second
    #[arg(long, value_name = "SECONDS")]
    pub end: Option<f64>,
    /// A picture of another size than the replaced movie: `bars` (all of it),
    /// `fill` (cut what sticks out), `stretch`, `keep` (leave its size)
    #[arg(long, default_value = "bars", value_name = "bars|fill|stretch|keep")]
    pub fit: Fit,
    /// Frames per second of the result; the speed stays
    #[arg(long, value_name = "FPS")]
    pub to_fps: Option<f64>,
    /// Loudness of the sound: `peak` or a number of LUFS
    #[arg(long, allow_hyphen_values = true, value_name = "peak|LUFS")]
    pub normalize: Option<String>,
    /// Gain of the sound, dB
    #[arg(long, allow_hyphen_values = true, value_name = "DB")]
    pub gain: Option<f64>,
    /// Fade the sound in, seconds
    #[arg(long, value_name = "SECONDS")]
    pub fade_in: Option<f64>,
    /// Fade the sound out, seconds
    #[arg(long, value_name = "SECONDS")]
    pub fade_out: Option<f64>,
    /// Frame rate written into the movie: `30`, `29.97` or `30000/1001`
    /// (default: the source's); it changes the speed
    #[arg(long)]
    pub fps: Option<String>,
    /// VP6 quantizer 0..63, higher is better quality and larger (game: 60)
    #[arg(long, default_value_t = 52)]
    pub quantizer: u8,
    /// Key frame at least every N frames
    #[arg(long, default_value_t = 30)]
    pub keyframe_interval: u32,
    /// New subtitles, SRT or WebVTT, for each language: `en=file.srt`. The
    /// first file sets the times; languages without a file show its text
    #[arg(long, value_name = "LANGUAGE=FILE", conflicts_with = "output")]
    pub subtitles: Vec<String>,
    /// Write the new movie to this file instead of the game
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    #[command(flatten)]
    pub mode: crate::workspace_cmd::EditMode,
}

pub fn info(args: &InfoArgs) -> Result<()> {
    if args.path.is_dir() {
        let movies = video::game_movies(&args.path)?;
        let mut rows = Vec::new();
        for m in &movies {
            let data = fs::read(&m.path).with_context(|| m.rel_path.clone())?;
            let info = video::info(&data).with_context(|| m.rel_path.clone())?;
            if args.json {
                rows.push(serde_json::json!({ "path": m.rel_path, "size": m.len, "info": info }));
                continue;
            }
            let v = info.video.as_ref().map_or("-".to_owned(), |v| {
                format!(
                    "{}x{} {} frames {:.2} fps {:.1} s",
                    v.header.width, v.header.height, v.frames, v.fps, v.duration
                )
            });
            let a = info.audio.as_ref().map_or("-".to_owned(), |a| {
                format!(
                    "{} {} ch {} Hz {:.1} s",
                    a.codec, a.header.channels, a.header.sample_rate, a.duration
                )
            });
            out!(
                "{:40} {:>10}  {:5} {v:42} {a}",
                m.rel_path,
                m.len,
                info.format
            );
        }
        if args.json {
            out!("{}", serde_json::to_string_pretty(&rows)?);
        } else {
            out!("{} movies", movies.len());
        }
        return Ok(());
    }
    let data = fs::read(&args.path).with_context(|| args.path.display().to_string())?;
    let info = video::info(&data)?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&info)?);
        return Ok(());
    }
    out!("format: {}", info.format);
    if let Some(v) = &info.video {
        let h = &v.header;
        out!(
            "video: {} {}x{}, {} frames ({} in header), {} key frames, {:.4} fps ({}/{}), {:.2} s",
            String::from_utf8_lossy(&h.codec),
            h.width,
            h.height,
            v.frames,
            h.frame_count,
            v.key_frames,
            v.fps,
            h.rate_num,
            h.rate_den,
            v.duration
        );
        out!(
            "       largest frame {} bytes (header {}), quantizers {:?}",
            v.largest_frame,
            h.largest_frame,
            v.quantizers
        );
    }
    if let Some(a) = &info.audio {
        out!(
            "audio: {}, {} channels, {} Hz, {} samples, {:.2} s, {} chunks",
            a.codec,
            a.header.channels,
            a.header.sample_rate,
            a.header.sample_count,
            a.duration,
            a.chunks
        );
    }
    Ok(())
}

fn movie_path(movie: &str, game: Option<&Path>) -> Result<PathBuf> {
    match game {
        Some(dir) => Ok(video::find_movie(dir, movie)?.path),
        None => Ok(PathBuf::from(movie)),
    }
}

pub fn export(args: &ExportArgs) -> Result<()> {
    let path = movie_path(&args.movie, args.game.as_deref())?;
    let data = fs::read(&path).with_context(|| path.display().to_string())?;
    let stem = path
        .file_stem()
        .map_or("movie".into(), |s| s.to_string_lossy().into_owned());
    fs::create_dir_all(&args.output)?;
    let mut did = false;
    if args.audio {
        match video::decode_audio(&data)? {
            Some(pcm) => {
                let out = args.output.join(format!("{stem}.wav"));
                fs::write(&out, wav(&pcm.samples, pcm.channels, pcm.sample_rate))?;
                out!(
                    "{} ({:.2} s)",
                    out.display(),
                    pcm.frames() as f64 / pcm.sample_rate as f64
                );
            }
            None => out!("no audio track"),
        }
        did = true;
    }
    let mut frames: Vec<usize> = args.frame.clone();
    if args.key_frames {
        let movie = Movie::parse(&data)?;
        frames.extend(
            movie
                .frames()
                .enumerate()
                .filter(|(_, (k, _))| *k)
                .map(|(i, _)| i),
        );
    }
    let mut decoded = (!frames.is_empty())
        .then(|| MovieFrames::new(&data[..]))
        .transpose()?;
    for index in frames {
        let decoded = decoded.as_mut().expect("frames");
        let shown = index.min(decoded.len() - 1);
        let pic = decoded.display(shown)?;
        let out = if args.y4m {
            let out = args.output.join(format!("{stem}_{shown:05}.y4m"));
            let mut bytes = input::y4m_header(pic.width, pic.height, (30, 1)).into_bytes();
            bytes.extend_from_slice(b"FRAME\n");
            for plane in &pic.planes {
                bytes.extend_from_slice(plane);
            }
            fs::write(&out, bytes)?;
            out
        } else {
            let out = args.output.join(format!("{stem}_{shown:05}.png"));
            fs::write(&out, pic.to_png()?)?;
            out
        };
        if shown == index {
            out!("{}", out.display());
        } else {
            out!("{} (the movie has {} frames)", out.display(), shown + 1);
        }
        did = true;
    }
    if let Some(target) = &args.decode {
        decode_all(&data, target, &args.output)?;
        did = true;
    }
    if let Some(target) = &args.ffmpeg {
        let target = if target.is_absolute() {
            target.clone()
        } else {
            args.output.join(target)
        };
        let status = Command::new(ffmpeg()?)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&path)
            .arg(&target)
            .stdin(Stdio::null())
            .status()
            .context("running ffmpeg")?;
        if !status.success() {
            bail!("ffmpeg failed ({status})");
        }
        out!("{}", target.display());
        did = true;
    }
    if let (true, Some(dir)) = (args.subtitles, &args.game) {
        let (game, index) = crate::level_cmd::open_index_with(dir, None)?;
        let ws = Workspace::for_game(&game, None)?;
        let lines = movie_subtitles::read(&game, &ws, &index, &args.movie)?;
        let mut languages: Vec<&String> = lines.iter().flat_map(|l| l.texts.keys()).collect();
        languages.sort();
        languages.dedup();
        for language in &languages {
            let out = args.output.join(format!("{stem}.{language}.srt"));
            let text = movie_subtitles::to_srt(&movie_subtitles::of_language(&lines, language));
            fs::write(&out, text)?;
            out!("{}", out.display());
        }
        if languages.is_empty() {
            out!("no subtitles");
        }
        did = true;
    }
    if !did {
        bail!(
            "nothing to export: use --audio, --subtitles, --frame, --key-frames, --decode or \
             --ffmpeg"
        );
    }
    Ok(())
}

/// Every frame through the built-in decoder into one Y4M stream.
fn decode_all(data: &[u8], target: &Path, dir: &Path) -> Result<()> {
    use std::io::Write;
    let mut frames = MovieFrames::new(data)?;
    let header = *frames.header();
    let rate = (header.rate_num.max(1), header.rate_den.max(1));
    let mut out: Box<dyn Write> = if target == Path::new("-") {
        Box::new(std::io::BufWriter::new(std::io::stdout().lock()))
    } else {
        let path = if target.is_absolute() {
            target.to_owned()
        } else {
            dir.join(target)
        };
        Box::new(std::io::BufWriter::new(
            fs::File::create(&path).with_context(|| path.display().to_string())?,
        ))
    };
    let start = std::time::Instant::now();
    let mut decode_time = std::time::Duration::ZERO;
    let mut rgba_time = std::time::Duration::ZERO;
    let mut rgba = Vec::new();
    let mut header_written = false;
    for i in 0..frames.len() {
        let t = std::time::Instant::now();
        frames.seek(i)?;
        decode_time += t.elapsed();
        // What a player does with the picture (for the speed report).
        let t = std::time::Instant::now();
        frames.rgba(i, &mut rgba)?;
        rgba_time += t.elapsed();
        let pic = frames.display(i)?;
        if !header_written {
            out.write_all(input::y4m_header(pic.width, pic.height, rate).as_bytes())?;
            header_written = true;
        }
        out.write_all(b"FRAME\n")?;
        for plane in &pic.planes {
            out.write_all(plane)?;
        }
    }
    out.flush()?;
    let n = frames.len() as f64;
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / n.max(1.0);
    eprintln!(
        "{} frames in {:.2} s: decoding {:.0} frames/s ({:.2} ms per frame), RGBA {:.2} ms per frame",
        frames.len(),
        start.elapsed().as_secs_f64(),
        n / decode_time.as_secs_f64().max(1e-9),
        ms(decode_time),
        ms(rgba_time),
    );
    Ok(())
}

fn ffmpeg() -> Result<PathBuf> {
    import::ffmpeg().ok_or_else(|| {
        anyhow::anyhow!("ffmpeg was not found (install it or set FFMPEG=/path/to/ffmpeg)")
    })
}

fn parse_fps(s: &str) -> Result<(u32, u32)> {
    if let Some((n, d)) = s.split_once('/') {
        let (n, d): (u32, u32) = (n.trim().parse()?, d.trim().parse()?);
        if n == 0 || d == 0 {
            bail!("bad frame rate {s}");
        }
        return Ok((n, d));
    }
    let f: f64 = s
        .trim()
        .parse()
        .with_context(|| format!("bad frame rate {s}"))?;
    import::rate_of(f).with_context(|| format!("bad frame rate {s}"))
}

/// Nothing but the subtitles changes.
fn only_subtitles(args: &ImportArgs) -> bool {
    !args.subtitles.is_empty()
        && args.video.is_none()
        && args.audio.is_none()
        && !args.no_audio
        && args.fps.is_none()
        && args.to_fps.is_none()
        && args.start.is_none()
        && args.end.is_none()
        && args.normalize.is_none()
        && args.gain.is_none()
        && args.fade_in.is_none()
        && args.fade_out.is_none()
}

/// Records the subtitles and returns the streams they change.
fn import_subtitles(
    game: &GameInstance,
    ws: &mut Workspace,
    movie: &str,
    files: &[(String, Vec<movie_subtitles::TimedText>)],
    args: &ImportArgs,
) -> Result<Vec<String>> {
    let (_, index) =
        crate::level_cmd::open_index_with(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    let done = movie_subtitles::import(game, ws, &index, movie, files)?;
    for w in &done.warnings {
        eprintln!("warning: {w}");
    }
    out!("{}: {} subtitles", done.movie, done.lines);
    Ok(done.streams)
}

pub fn import(args: &ImportArgs) -> Result<()> {
    let subtitles = args
        .subtitles
        .iter()
        .map(|s| {
            let (language, path) = s
                .split_once('=')
                .with_context(|| format!("`{s}`: give LANGUAGE=FILE, `en=movie.srt`"))?;
            Ok((language.trim().to_owned(), PathBuf::from(path)))
        })
        .collect::<Result<Vec<_>>>()?;
    let subtitles = movie_subtitles::read_files(subtitles)?;
    let target = video::find_movie(&args.game_dir, &args.movie)?;
    let key = doctor_toolkit::workspace::FileKey::loose(&target.rel_path);
    let game = doctor_toolkit::game::GameInstance::open(&args.game_dir)?;
    if only_subtitles(args) {
        let mut ws = crate::workspace_cmd::open_for_edit(&game, &args.mode)?;
        let streams = import_subtitles(&game, &mut ws, &target.rel_path, &subtitles, args)?;
        return crate::workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams);
    }
    let mut ws = (args.output.is_none())
        .then(|| crate::workspace_cmd::open_for_edit(&game, &args.mode))
        .transpose()?;
    // The workspace version: an earlier import, or the original.
    let original = match &ws {
        Some(ws) => ws.current_file(&game, &key)?,
        None => fs::read(&target.path)?,
    };
    let audio = if args.no_audio {
        AudioSource::None
    } else if let Some(a) = &args.audio {
        AudioSource::File(a.clone())
    } else if args.keep_audio {
        AudioSource::Old
    } else {
        AudioSource::Keep
    };
    let rate = args.fps.as_deref().map(parse_fps).transpose()?;
    let mut done = 0usize;
    let mut progress = |n: usize| {
        done = n;
        if n.is_multiple_of(100) {
            eprint!("\r{n} frames");
        }
    };
    let mut opts = BuildOptions {
        rate,
        encoder: EncoderConfig {
            quantizer: args.quantizer.min(63),
            keyframe_interval: args.keyframe_interval.max(1),
            ..EncoderConfig::default()
        },
        cut: Cut {
            start: args.start,
            end: args.end,
            fit: args.fit,
            to_rate: args.to_fps,
            normalize: args.normalize.clone(),
            gain: args.gain,
            fade_in: args.fade_in,
            fade_out: args.fade_out,
        },
        progress: Some(&mut progress),
    };
    let imported = import::build_from_files(args.video.as_deref(), &audio, &original, &mut opts)?;
    if done > 0 {
        eprintln!("\r{done} frames encoded");
    }
    for w in &imported.warnings {
        eprintln!("warning: {w}");
    }
    let movie = imported.movie;
    let info = video::info(&movie)?;
    if let Some(v) = &info.video {
        out!(
            "{}x{}, {} frames ({} key), {:.3} fps, largest frame {} bytes, {} bytes",
            v.header.width,
            v.header.height,
            v.frames,
            v.key_frames,
            v.fps,
            v.largest_frame,
            movie.len()
        );
    }
    if let Some(a) = &info.audio {
        out!(
            "audio: {} ch, {} Hz, {:.2} s",
            a.header.channels,
            a.header.sample_rate,
            a.duration
        );
    }
    match &args.output {
        Some(out) => {
            fs::write(out, &movie)?;
            out!("wrote {}", out.display());
        }
        None => {
            let ws = ws.as_mut().expect("opened without --output");
            let label = format!("Import movie {}", target.rel_path);
            let mut streams = vec![doctor_toolkit::workspace::FILES.to_owned()];
            let since = ws.head();
            ws.set_file(&game, &key, movie, &label)?;
            if !subtitles.is_empty() {
                match import_subtitles(&game, ws, &target.rel_path, &subtitles, args) {
                    Ok(more) => streams.extend(more),
                    Err(e) => {
                        if ws.head() > since {
                            ws.rollback(since)?;
                        }
                        return Err(e);
                    }
                }
                if ws.head() > since + 1 {
                    ws.squash(since, &label)?;
                }
            }
            out!("{key}: recorded");
            crate::workspace_cmd::finish_edit(&game, ws, &args.mode, streams)?;
        }
    }
    Ok(())
}
