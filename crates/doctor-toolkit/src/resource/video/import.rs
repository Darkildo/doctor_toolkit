//! Movie import from files: picks the reader by content and, for formats the
//! toolkit does not read itself (MP4, MKV, MP3…), converts through ffmpeg when
//! it is installed. ffmpeg is optional: Y4M, WAV, game movies, AVI and FLV with
//! VP6 need nothing else.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{AudioInput, BuildOptions, Movie, VideoInput, build_movie, input};
use crate::{Error, Result};

/// Where the new movie's audio comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSource {
    /// Keep the audio of the movie being replaced (or of a `.vp6` video source).
    Keep,
    /// No audio track.
    None,
    /// A WAV file, or any audio file ffmpeg reads.
    File(PathBuf),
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
            "{}: not Y4M, WAV, a game movie, AVI or FLV with VP6; converting it needs ffmpeg \
             (install it or set FFMPEG=/path/to/ffmpeg)",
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

/// Reads audio from a WAV file, or converts any other file with ffmpeg.
pub fn read_audio_file(path: &Path) -> Result<input::Pcm> {
    if magic(path, 4)? == b"RIFF" {
        let data = std::fs::read(path).map_err(|e| Error::io(path, e))?;
        // An AVI file or a WAV file of a compressed or rare format goes to
        // ffmpeg like any other.
        let other = data.get(8..12) != Some(b"WAVE");
        match input::read_wav(&data) {
            Err(_) if other => {}
            Err(Error::InvalidArgument(_)) if ffmpeg().is_some() => {}
            result => return result,
        }
    }
    let out = ffmpeg_command(need_ffmpeg(path)?)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-f", "wav", "-acodec", "pcm_s16le", "-"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Error::io(path, e))?;
    if !out.status.success() {
        return Err(Error::InvalidArgument(format!(
            "ffmpeg could not convert {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    input::read_wav(&out.stdout)
}

/// Result of [`build_from_files`].
pub struct Imported {
    pub movie: Vec<u8>,
    pub warnings: Vec<String>,
}

/// Builds a replacement for the movie `original` (its bytes) from files.
/// `video` defaults to the original itself (to change only the audio or rate).
pub fn build_from_files(
    video: Option<&Path>,
    audio: &AudioSource,
    original: &[u8],
    opts: &mut BuildOptions<'_>,
) -> Result<Imported> {
    let mut warnings = Vec::new();
    let audio_in = match audio {
        AudioSource::None => AudioInput::None,
        AudioSource::File(p) => AudioInput::Pcm(read_audio_file(p)?),
        AudioSource::Keep => AudioInput::Keep,
    };
    // With a new picture, "keep" re-encodes the original movie's audio.
    let original_audio = || -> AudioInput {
        match Movie::parse(original).ok().map(|m| m.decode_audio()) {
            Some(Ok(Some(pcm))) => AudioInput::Pcm(pcm),
            _ => AudioInput::None,
        }
    };
    let Some(path) = video else {
        return Ok(Imported {
            movie: build_movie(VideoInput::Movie(original), audio_in, opts)?,
            warnings,
        });
    };
    let head = magic(path, 9)?;
    let is_movie = head.starts_with(b"MVhd") || head.starts_with(b"SCHl");
    let audio_for_new = |a: AudioInput| match a {
        AudioInput::Keep => original_audio(),
        other => other,
    };
    let read = || std::fs::read(path).map_err(|e| Error::io(path, e));
    // AVI and FLV are read here only when their frames can go into the movie as
    // they are; `Err(InvalidArgument)` means another codec, for ffmpeg.
    let frames = if head.starts_with(b"RIFF") {
        Some(input::read_avi_vp6(&read()?))
    } else if head.starts_with(b"FLV") {
        Some(input::read_flv_vp6(&read()?))
    } else {
        None
    };
    let frames = match frames {
        Some(Ok(f)) if f.repeated > 0 && ffmpeg().is_none() => {
            warnings.push(format!(
                "{} frame(s) that repeat the one before were left out: the video is shorter \
                 than its source (with ffmpeg installed they are kept)",
                f.repeated
            ));
            Some(f)
        }
        Some(Ok(f)) if f.repeated > 0 => None,
        Some(Ok(f)) => Some(f),
        Some(Err(Error::InvalidArgument(why))) if ffmpeg().is_none() => {
            return Err(Error::InvalidArgument(format!(
                "{why}; converting it needs ffmpeg \
                 (install it or set FFMPEG=/path/to/ffmpeg)"
            )));
        }
        Some(Err(Error::InvalidArgument(_))) | None => None,
        Some(Err(e)) => return Err(e),
    };
    let movie = if head.starts_with(b"YUV4MPEG2") {
        let file = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
        let mut reader = std::io::BufReader::new(file);
        build_movie(VideoInput::Y4m(&mut reader), audio_for_new(audio_in), opts)?
    } else if is_movie {
        build_movie(VideoInput::Movie(&read()?), audio_in, opts)?
    } else if let Some(frames) = frames {
        if frames.top_down {
            warnings.push(
                "FLV VP6 is stored top-down: the game shows it upside down unless the source \
                 was flipped before encoding"
                    .to_owned(),
            );
        }
        build_movie(VideoInput::Frames(frames), audio_for_new(audio_in), opts)?
    } else {
        convert_video(path, audio_for_new(audio_in), opts)?
    };
    warnings.extend(length_warning(&movie, audio));
    Ok(Imported { movie, warnings })
}

/// Any other video, decoded by ffmpeg: square pixels, an even size.
fn convert_video(path: &Path, audio: AudioInput, opts: &mut BuildOptions<'_>) -> Result<Vec<u8>> {
    let mut child = ffmpeg_command(need_ffmpeg(path)?)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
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
    let mut reader = std::io::BufReader::new(stdout);
    let result = build_movie(VideoInput::Y4m(&mut reader), audio, opts);
    drop(reader);
    let status = child.wait().map_err(|e| Error::io(path, e))?;
    let movie = result?;
    if !status.success() {
        return Err(Error::InvalidArgument(format!(
            "ffmpeg could not convert {}",
            path.display()
        )));
    }
    Ok(movie)
}

/// The picture and the sound of a movie should last equally long.
fn length_warning(movie: &[u8], source: &AudioSource) -> Option<String> {
    let info = Movie::parse(movie).ok()?.info();
    let (video, audio) = (info.video?.duration, info.audio?.duration);
    if (video - audio).abs() <= 0.5 {
        return None;
    }
    let hint = match source {
        AudioSource::Keep => {
            ": the sound of the replaced movie was kept; give an audio file, \
             or the video itself as the audio file"
        }
        _ => "",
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
}
