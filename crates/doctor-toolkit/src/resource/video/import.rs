//! Movie import from files: picks the reader by content and, for formats the
//! toolkit does not read itself (MP4, MKV, AAC…), converts through ffmpeg when
//! it is installed. ffmpeg is optional.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use super::source::{AviFile, Fit, FrameSource, ImageFolder, MovieSource, Shape, Shaped};
use super::{AudioInput, BuildOptions, Movie, VideoInput, build_movie, input};
use crate::resource::audio_input::{self, SoundFile};
use crate::sound_import::{Note, SoundOptions, Source, Target, prepare};
use crate::{Error, Result};

/// Where the new movie's audio comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSource {
    /// The sound of the video file; when it has none, or there is no video
    /// file, the sound of the movie being replaced.
    Keep,
    /// The sound of the movie being replaced, whatever the video file has.
    Old,
    /// No audio track.
    None,
    /// A sound file, or the sound of a video.
    File(PathBuf),
}

/// What [`build_from_files`] takes of the files. The part, the loudness and
/// the fades are those of [`SoundOptions`]; the part is cut out of the picture
/// and of the sound of the video file alike.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct Cut {
    /// Take the video from this second.
    pub start: Option<f64>,
    /// Up to this second.
    pub end: Option<f64>,
    /// A picture of another size than the movie being replaced (1280x720 in
    /// the game): `bars` (all of it, black bars) [default], `fill` (cut what
    /// sticks out), `stretch`, `keep` (leave its size).
    pub fit: Fit,
    /// Frames per second of the result with the speed unchanged: frames are
    /// left out or repeated.
    pub to_rate: Option<f64>,
    /// Loudness of the sound: `peak` or a number of LUFS.
    pub normalize: Option<String>,
    /// Gain, dB, after `normalize`.
    pub gain: Option<f64>,
    /// Fade in and out of the sound, seconds.
    pub fade_in: Option<f64>,
    pub fade_out: Option<f64>,
}

impl Cut {
    fn sound(&self, part: bool) -> SoundOptions {
        SoundOptions {
            start: self.start.filter(|_| part),
            end: self.end.filter(|_| part),
            normalize: self.normalize.clone(),
            gain: self.gain,
            fade_in: self.fade_in,
            fade_out: self.fade_out,
            ..SoundOptions::default()
        }
    }

    fn cuts(&self) -> bool {
        self.start.is_some() || self.end.is_some()
    }

    fn sound_changes(&self) -> bool {
        self.normalize.is_some()
            || self.gain.is_some()
            || self.fade_in.is_some()
            || self.fade_out.is_some()
    }
}

/// Frames per second as a fraction (`29.97` as the movies of the game have
/// it).
pub fn rate_of(fps: f64) -> Option<(u32, u32)> {
    if !(0.5..=240.0).contains(&fps) {
        None
    } else if (fps - 29.97).abs() < 0.005 {
        Some(super::container::NTSC_RATE)
    } else if fps.fract() == 0.0 {
        Some((fps as u32, 1))
    } else {
        Some(((fps * 1000.0).round() as u32, 1000))
    }
}

/// A command that runs `program` (ffmpeg) without a console window of its
/// own: on Windows a program without a console would open one for it.
pub(crate) fn ffmpeg_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The ffmpeg executable (`$FFMPEG` or `ffmpeg` on the `PATH`), if it runs.
pub fn ffmpeg() -> Option<PathBuf> {
    let name = std::env::var_os("FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    ffmpeg_command(&name)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
        .then(|| PathBuf::from(name))
}

fn need_ffmpeg(path: &Path) -> Result<PathBuf> {
    ffmpeg().ok_or_else(|| {
        Error::InvalidArgument(format!(
            "{}: the toolkit reads Y4M, movies of the game, AVI (Motion JPEG, no compression, VP6), \
             FLV with VP6 and folders of pictures itself; any other video (MP4, MKV, WebM) needs \
             ffmpeg (install it or set FFMPEG=/path/to/ffmpeg)",
            path.display()
        ))
    })
}

fn magic(path: &Path, len: usize) -> Result<Vec<u8>> {
    let mut head = vec![0u8; len];
    let mut f = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    let n = f.read(&mut head).map_err(|e| Error::io(path, e))?;
    head.truncate(n);
    Ok(head)
}

fn no_sound(path: &Path) -> Error {
    Error::InvalidArgument(format!("{} has no sound", path.display()))
}

/// Reads the sound of a file: see [`read_sound_file`].
pub fn read_audio_file(path: &Path) -> Result<input::Pcm> {
    read_sound_file(path).map(|sound| sound.pcm)
}

/// Reads a sound file of a format the toolkit knows
/// ([`crate::resource::audio_input`]) or the sound of a movie of the game;
/// any other file is converted with ffmpeg.
pub fn read_sound_file(path: &Path) -> Result<SoundFile> {
    let head = magic(path, 12)?;
    let known = |ext: &str| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    };
    // Containers of video are not read whole to find out.
    let foreign = head.get(4..8) == Some(b"ftyp") || head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]);
    let mut why = String::new();
    if head.get(8..12) == Some(b"AVI ") {
        let sound = AviFile::open(path)?
            .sound()?
            .ok_or_else(|| no_sound(path))?;
        match audio_input::decode(&sound) {
            Ok(Some(sound)) => {
                return Ok(SoundFile {
                    format: format!("AVI, {}", sound.format),
                    loop_points: None,
                    ..sound
                });
            }
            Err(e) if ffmpeg().is_none() => return Err(e),
            _ => {}
        }
    } else if !foreign {
        let data = std::fs::read(path).map_err(|e| Error::io(path, e))?;
        if data.starts_with(b"MVhd") || data.starts_with(b"SCHl") {
            let pcm = Movie::parse(&data)?
                .decode_audio()?
                .ok_or_else(|| no_sound(path))?;
            return Ok(SoundFile {
                pcm,
                format: "VP6 movie".to_owned(),
                loop_points: None,
                clipped: 0,
            });
        }
        match audio_input::decode(&data) {
            Ok(Some(sound)) => return Ok(sound),
            Ok(None) => {}
            // A rare kind of a known format may be known to ffmpeg.
            Err(Error::InvalidArgument(text)) if ffmpeg().is_some() => why = text,
            Err(e) => return Err(e),
        }
    }
    let Some(program) = ffmpeg() else {
        return Err(Error::InvalidArgument(format!(
            "{}: {}; WAV, AIFF, FLAC, Ogg Vorbis, MP3 and SNU are read without other programs, \
             anything else needs ffmpeg (install it or set FFMPEG=/path/to/ffmpeg)",
            path.display(),
            if known("opus") || head.starts_with(b"OggS") {
                "an Ogg file without Vorbis sound (Opus?)"
            } else {
                "not a sound the toolkit reads itself"
            }
        )));
    };
    let out = ffmpeg_command(program)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-vn", "-f", "wav", "-acodec", "pcm_s16le", "-"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error::io(path, e))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(Error::InvalidArgument(format!(
            "ffmpeg could not convert {}: {}",
            path.display(),
            [why.as_str(), text.trim()]
                .into_iter()
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    let pcm = input::read_wav(&out.stdout)?;
    Ok(SoundFile {
        pcm,
        format: "ffmpeg".to_owned(),
        loop_points: None,
        clipped: 0,
    })
}

/// Result of [`build_from_files`].
pub struct Imported {
    pub movie: Vec<u8>,
    pub warnings: Vec<String>,
}

/// Builds a replacement for the movie `original` (its bytes) from files.
/// `video` defaults to the original itself (to change only the audio or rate);
/// a folder is a sequence of pictures.
///
/// VP6 frames are copied as they are when nothing of the picture changes;
/// everything else is decoded, fitted and encoded.
pub fn build_from_files(
    video: Option<&Path>,
    audio: &AudioSource,
    original: &[u8],
    opts: &mut BuildOptions<'_>,
) -> Result<Imported> {
    let cut = opts.cut.clone();
    for (value, what) in [(cut.start, "start"), (cut.end, "end")] {
        if value.is_some_and(|v| !v.is_finite() || v < 0.0) {
            return Err(Error::InvalidArgument(format!(
                "{what}: give a number of seconds from 0"
            )));
        }
    }
    let mut warnings = Vec::new();
    let old = Movie::parse(original).ok();
    let old_size = old
        .as_ref()
        .and_then(|m| m.video)
        .map(|h| (usize::from(h.width) & !1, usize::from(h.height) & !1));
    let shape = Shape {
        start: cut.start.unwrap_or(0.0),
        end: cut.end,
        rate: match cut.to_rate {
            Some(fps) => Some(rate_of(fps).ok_or_else(|| {
                Error::InvalidArgument(format!("{fps} frames per second: give 0.5 to 240"))
            })?),
            None => None,
        },
        size: old_size.filter(|s| s.0 >= 16 && s.1 >= 16),
        fit: cut.fit,
    };

    let head = match video {
        Some(path) if path.is_dir() => Vec::new(),
        Some(path) => magic(path, 12)?,
        None => original.get(..12).unwrap_or(original).to_vec(),
    };
    // The sound, and whether the part is cut out of it too.
    let silent = |path: &Path| path.is_dir() || head.starts_with(b"YUV4MPEG2");
    let decoded = match audio {
        AudioSource::None => None,
        AudioSource::File(path) => Some((read_sound_file(path)?, Some(path.as_path()) == video)),
        AudioSource::Keep if video.is_some_and(|p| !silent(p)) => {
            match read_sound_file(video.expect("checked")) {
                Ok(sound) => Some((sound, true)),
                Err(e) => {
                    warnings.push(format!("no sound was taken from the video: {e}"));
                    sound_of(original).map(|s| (s, false))
                }
            }
        }
        AudioSource::Keep | AudioSource::Old => sound_of(original).map(|s| (s, video.is_none())),
    };

    let kept_old = matches!(audio, AudioSource::Keep)
        && video.is_some()
        && decoded.as_ref().is_some_and(|(_, part)| !part);

    // VP6 frames that can be copied.
    let keeps = |size: (u16, u16)| {
        let size = (usize::from(size.0) & !1, usize::from(size.1) & !1);
        shape.rate.is_none() && (shape.size.is_none_or(|s| s == size) || shape.fit == Fit::Keep)
    };
    let read = || match video {
        Some(path) => std::fs::read(path).map_err(|e| Error::io(path, e)),
        None => Ok(original.to_vec()),
    };
    let is_movie = video.is_none() || head.starts_with(b"MVhd") || head.starts_with(b"SCHl");
    let mut data = Vec::new();
    let mut upside_down = false;
    if is_movie {
        data = read()?;
        let untouched = !cut.cuts() && !cut.sound_changes();
        let header = Movie::parse(&data)?.video;
        if matches!(audio, AudioSource::Keep)
            && untouched
            && header.is_none_or(|h| keeps((h.width, h.height)))
        {
            // Everything stays byte for byte.
            let movie = build_movie(VideoInput::Movie(&data), AudioInput::Keep, opts)?;
            return Ok(Imported { movie, warnings });
        }
    } else if head.starts_with(b"FLV") || head.get(8..12) == Some(b"AVI ") {
        let frames = if head.starts_with(b"FLV") {
            input::read_flv_vp6(&read()?)
        } else {
            read_avi_frames(video.expect("not a movie"))
        };
        match frames {
            Ok(f) => {
                let rate = opts.rate.or(f.rate).unwrap_or(super::container::NTSC_RATE);
                // A frame that repeats the one before is a frame of its own.
                upside_down = f.top_down;
                if f.repeated > 0 && ffmpeg().is_none() {
                    warnings.push(format!(
                        "{} frame(s) that repeat the one before were left out: the video is \
                         shorter than its source (with ffmpeg installed they are kept)",
                        f.repeated
                    ));
                }
                if f.repeated == 0 || ffmpeg().is_none() {
                    data = super::mux(f.width, f.height, rate, &f.frames, None);
                }
            }
            Err(Error::InvalidArgument(_)) => {}
            Err(e) => return Err(e),
        }
    }

    let sound = |decoded: Option<(SoundFile, bool)>, warnings: &mut Vec<String>| {
        let Some((file, part)) = decoded else {
            return Ok(AudioInput::None);
        };
        if !(part && cut.cuts()) && !cut.sound_changes() {
            return Ok(AudioInput::Pcm(file.pcm));
        }
        let source = Source {
            file,
            pairs: Vec::new(),
        };
        let mut target = Target::stream(2);
        target.spec.sample_rate = super::MOVIE_AUDIO_RATE;
        let done = prepare(&source, &target, &cut.sound(part))?;
        // What is said of streamed sounds does not hold for movies.
        let kept = |n: &&Note| !matches!(n, Note::UnusualRate(_) | Note::FileLoopUnused(..));
        warnings.extend(done.notes.iter().filter(kept).map(Note::to_string));
        Ok::<_, Error>(AudioInput::Pcm(done.pcm))
    };

    let movie = if !data.is_empty() {
        let header = Movie::parse(&data)?
            .video
            .ok_or_else(|| Error::InvalidArgument("the source movie has no video".into()))?;
        // The game shows top-down frames (Flash) upside down: they are turned.
        let copy = !upside_down && keeps((header.width, header.height));
        match copy_part(&data, &shape).filter(|_| copy) {
            Some(frames) => {
                let frames = input::Vp6Frames {
                    width: header.width,
                    height: header.height,
                    rate: Some((header.rate_num, header.rate_den)),
                    frames,
                    top_down: false,
                    repeated: 0,
                };
                let sound = sound(decoded, &mut warnings)?;
                build_movie(VideoInput::Frames(frames), sound, opts)?
            }
            None => {
                let mut source = MovieSource::new(&data[..], upside_down)?;
                let sound = sound(decoded, &mut warnings)?;
                pictures(&mut source, &shape, sound, opts)?
            }
        }
    } else {
        let path = video.expect("a movie has data");
        let sound = sound(decoded, &mut warnings)?;
        if path.is_dir() {
            let mut folder = Timed(ImageFolder::open(path)?, opts.rate);
            pictures(&mut folder, &shape, sound, opts)?
        } else if head.starts_with(b"YUV4MPEG2") {
            let file = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
            let mut reader = input::Y4mReader::new(std::io::BufReader::new(file))?;
            pictures(&mut reader, &shape, sound, opts)?
        } else {
            let avi = (head.get(8..12) == Some(b"AVI "))
                .then(|| AviFile::open(path))
                .transpose()?;
            match avi.map(|a| (a.readable(), a)) {
                Some((Ok(()), mut file)) => pictures(&mut file, &shape, sound, opts)?,
                Some((Err(why), _)) if ffmpeg().is_none() => {
                    return Err(Error::InvalidArgument(format!(
                        "{why}: converting it needs ffmpeg (install it or set \
                         FFMPEG=/path/to/ffmpeg)"
                    )));
                }
                _ => convert_video(path, &shape, sound, opts)?,
            }
        }
    };
    if let (Some(new), Some(old)) = (Movie::parse(&movie)?.video, old_size)
        && (usize::from(new.width), usize::from(new.height)) != old
    {
        warnings.push(format!(
            "the picture is {}x{}, that of the replaced movie {}x{}: how the game shows another \
             size was not checked",
            new.width, new.height, old.0, old.1
        ));
    }
    warnings.extend(length_warning(&movie, kept_old));
    Ok(Imported { movie, warnings })
}

/// The sound of a movie of the game.
fn sound_of(movie: &[u8]) -> Option<SoundFile> {
    let pcm = Movie::parse(movie).ok()?.decode_audio().ok()??;
    Some(SoundFile {
        pcm,
        format: "VP6 movie".to_owned(),
        loop_points: None,
        clipped: 0,
    })
}

/// The VP6 frames of an AVI file; the whole file is only read when it has
/// them.
fn read_avi_frames(path: &Path) -> Result<input::Vp6Frames> {
    if let Ok(file) = AviFile::open(path)
        && !file.is_vp6()
    {
        return Err(Error::InvalidArgument("not VP6".into()));
    }
    input::read_avi_vp6(&std::fs::read(path).map_err(|e| Error::io(path, e))?)
}

/// The frames of the part of a movie as they are; `None` when it does not
/// start with a key frame.
fn copy_part(movie: &[u8], shape: &Shape) -> Option<Vec<(bool, Vec<u8>)>> {
    let movie = Movie::parse(movie).ok()?;
    let h = movie.video?;
    let fps = f64::from(h.rate_num.max(1)) / f64::from(h.rate_den.max(1));
    let first = (shape.start * fps).round() as usize;
    let last = shape.end.map_or(usize::MAX, |e| (e * fps).round() as usize);
    let frames: Vec<(bool, Vec<u8>)> = movie
        .frames()
        .take(last)
        .skip(first)
        .map(|(key, f)| (key, f.to_vec()))
        .collect();
    frames.first()?.0.then_some(frames)
}

/// Encodes the pictures of a source.
fn pictures(
    source: &mut dyn FrameSource,
    shape: &Shape,
    sound: AudioInput,
    opts: &mut BuildOptions<'_>,
) -> Result<Vec<u8>> {
    let mut shaped = Shaped::new(source, shape)?;
    build_movie(VideoInput::Pictures(&mut shaped), sound, opts)
}

/// Pictures without a frame rate of their own get the one asked for.
struct Timed(ImageFolder, Option<(u32, u32)>);

impl FrameSource for Timed {
    fn size(&self) -> (usize, usize) {
        self.0.size()
    }

    fn rate(&self) -> Option<(u32, u32)> {
        self.1
    }

    fn next(&mut self) -> Result<Option<super::Picture>> {
        self.0.next()
    }

    fn skip(&mut self, frames: usize) -> Result<()> {
        self.0.skip(frames)
    }
}

/// Any other video, decoded by ffmpeg: square pixels, an even size.
fn convert_video(
    path: &Path,
    shape: &Shape,
    audio: AudioInput,
    opts: &mut BuildOptions<'_>,
) -> Result<Vec<u8>> {
    let mut command = ffmpeg_command(need_ffmpeg(path)?);
    command.args(["-hide_banner", "-loglevel", "error"]);
    // Its own cut spares decoding what comes before the part.
    if shape.start > 0.0 {
        command.args(["-ss", &shape.start.to_string()]);
    }
    if let Some(end) = shape.end {
        command.args(["-t", &(end - shape.start).max(0.0).to_string()]);
    }
    let mut child = command
        .arg("-i")
        .arg(path)
        .args([
            "-vf",
            "scale=trunc(iw*sar/2)*2:trunc(ih/2)*2,setsar=1",
            "-f",
            "yuv4mpegpipe",
            "-pix_fmt",
            "yuv420p",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| Error::io(path, e))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let rest = Shape {
        start: 0.0,
        end: None,
        ..*shape
    };
    let result = input::Y4mReader::new(std::io::BufReader::new(stdout))
        .and_then(|mut reader| pictures(&mut reader, &rest, audio, opts));
    let status = child.wait().map_err(|e| Error::io(path, e))?;
    match result {
        // It stops when nobody reads on: its own mistake is what counts.
        Err(e @ Error::InvalidArgument(_)) => Err(e),
        _ if !status.success() => Err(Error::InvalidArgument(format!(
            "ffmpeg could not convert {}",
            path.display()
        ))),
        result => result,
    }
}

/// The picture and the sound of a movie should last equally long.
fn length_warning(movie: &[u8], kept_old: bool) -> Option<String> {
    let info = Movie::parse(movie).ok()?.info();
    let (video, audio) = (info.video?.duration, info.audio?.duration);
    if (video - audio).abs() <= 0.5 {
        return None;
    }
    let hint = if kept_old {
        ": the video file has no sound, that of the replaced movie was kept; give an audio \
         file, or leave the movie without sound"
    } else {
        ""
    };
    Some(format!(
        "the picture lasts {video:.1} s and the sound {audio:.1} s{hint}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, data: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        (dir, path)
    }

    fn y4m(width: usize, height: usize, frames: usize) -> Vec<u8> {
        let mut data = input::y4m_header(width, height, (30, 1)).into_bytes();
        for _ in 0..frames {
            data.extend_from_slice(b"FRAME\n");
            data.extend(vec![128u8; width * height * 3 / 2]);
        }
        data
    }

    #[test]
    fn sound_of_another_length_is_reported() {
        let (_v, video) = file("v.y4m", &y4m(16, 16, 30));
        let sound = crate::resource::audio::wav(&vec![0i16; 48000 * 4], 1, 48000);
        let (_a, audio) = file("a.wav", &sound);
        let build = |audio: &AudioSource| {
            let mut opts = BuildOptions::default();
            build_from_files(Some(&video), audio, &[], &mut opts)
                .unwrap()
                .warnings
        };
        let warnings = build(&AudioSource::File(audio));
        assert_eq!(warnings, ["the picture lasts 1.0 s and the sound 4.0 s"]);
        assert!(build(&AudioSource::None).is_empty());
    }

    /// Needs ffmpeg; without it the error names it.
    #[test]
    fn other_codecs_and_odd_sizes_go_through_ffmpeg() {
        // An FLV with an H.264 tag and a WAV with 64-bit floats.
        let mut flv = b"FLV\x01\x01\0\0\0\x09\0\0\0\0".to_vec();
        flv.extend_from_slice(&[
            9, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0x17, 0, 0, 0, 0, 0, 0, 0, 16,
        ]);
        let (_f, flv) = file("h264.flv", &flv);
        let error = build_from_files(
            Some(&flv),
            &AudioSource::None,
            &[],
            &mut BuildOptions::default(),
        )
        .err()
        .expect("an empty H.264 track")
        .to_string();
        assert!(
            !error.contains("is not VP6") || error.contains("ffmpeg"),
            "{error}"
        );
        if ffmpeg().is_none() {
            return;
        }
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x03\0\x01\0".to_vec();
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&64000u32.to_le_bytes());
        wav.extend_from_slice(&[8, 0, 64, 0]);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(800u32 * 8).to_le_bytes());
        for _ in 0..800 {
            wav.extend_from_slice(&0.5f64.to_le_bytes());
        }
        let (_w, wav) = file("f64.wav", &wav);
        let pcm = read_audio_file(&wav).unwrap();
        assert_eq!((pcm.sample_rate, pcm.frames()), (8000, 800));
        // A picture of 33 x 17 (PPM: ffmpeg reads it as a video of one frame).
        let mut ppm = b"P6\n33 17\n255\n".to_vec();
        ppm.extend(vec![90u8; 33 * 17 * 3]);
        let (_p, ppm) = file("odd.ppm", &ppm);
        let built = build_from_files(
            Some(&ppm),
            &AudioSource::None,
            &[],
            &mut BuildOptions::default(),
        )
        .unwrap();
        let header = Movie::parse(&built.movie).unwrap().video.unwrap();
        assert_eq!((header.width, header.height), (32, 16));
    }

    fn info(movie: &[u8]) -> (usize, usize, usize, Option<f64>) {
        let info = Movie::parse(movie).unwrap().info();
        let v = info.video.unwrap();
        (
            v.header.width.into(),
            v.header.height.into(),
            v.frames as usize,
            info.audio.map(|a| (a.duration * 100.0).round() / 100.0),
        )
    }

    /// A part is cut out of the picture and of the sound, the picture gets
    /// the size of the replaced movie, a folder of pictures is a video too.
    #[test]
    fn a_part_is_cut_and_fitted_to_the_old_movie() {
        let tone = |seconds: f64| crate::testing::tone(seconds, 48_000);
        let (_o, old_video) = file("old.y4m", &y4m(32, 16, 60));
        let build = |video: Option<&Path>, audio: AudioSource, old: &[u8], cut: Cut| {
            let mut opts = BuildOptions {
                cut,
                ..BuildOptions::default()
            };
            build_from_files(video, &audio, old, &mut opts).unwrap()
        };
        let pcm = tone(2.0);
        let wav = crate::resource::audio::wav(&pcm.samples, pcm.channels, pcm.sample_rate);
        let (_a, wav) = file("old.wav", &wav);
        let plain = Cut {
            fit: Fit::Keep,
            ..Cut::default()
        };
        let old = build(Some(&old_video), AudioSource::File(wav), &[], plain).movie;
        assert_eq!(info(&old), (32, 16, 60, Some(2.0)));

        let part = Cut {
            start: Some(0.5),
            end: Some(1.5),
            ..Cut::default()
        };
        // The movie itself, cut, with its sound; frames are not encoded
        // again when the part starts at a key frame.
        let cut = build(None, AudioSource::Keep, &old, part.clone());
        assert_eq!(info(&cut.movie), (32, 16, 30, Some(1.0)));
        let start = Cut {
            end: Some(0.5),
            ..Cut::default()
        };
        let cut = build(None, AudioSource::Keep, &old, start);
        let frames = |m: &[u8]| -> Vec<Vec<u8>> {
            let m = Movie::parse(m).unwrap();
            m.frames().map(|(_, f)| f.to_vec()).collect()
        };
        assert_eq!(frames(&cut.movie), frames(&old)[..15]);

        // Another size and no sound of its own.
        let (_v, video) = file("new.y4m", &y4m(64, 64, 60));
        let new = build(Some(&video), AudioSource::Keep, &old, part);
        assert_eq!(info(&new.movie), (32, 16, 30, Some(2.0)));
        assert!(new.warnings.iter().any(|w| w.contains("has no sound")));
        let keep = Cut {
            fit: Fit::Keep,
            ..Cut::default()
        };
        let kept = build(Some(&video), AudioSource::None, &old, keep);
        assert_eq!(info(&kept.movie), (64, 64, 60, None));
        assert!(kept.warnings.iter().any(|w| w.contains("64x64")));

        let folder = tempfile::tempdir().unwrap();
        for i in 1..=3 {
            let png = crate::resource::pixels::encode_png(20, 20, &[200, 30, 30, 255].repeat(400))
                .unwrap();
            std::fs::write(folder.path().join(format!("frame{i}.png")), png).unwrap();
        }
        let shown = build(Some(folder.path()), AudioSource::None, &old, Cut::default());
        assert_eq!(info(&shown.movie), (32, 16, 3, None));
    }
}
