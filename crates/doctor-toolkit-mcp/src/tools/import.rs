//! Importing files and logic edits (`--allow-edits`, stage 57): a file into
//! an existing resource, sounds, movies and subtitles of the archives, and
//! wires of the logic graph. As the other writing tools, each call is one
//! undoable operation of the workspace with its diff; the game files are
//! not changed before `apply`.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::import::file::{self, FileOptions, FileTarget};
use doctor_toolkit::level::edit::as_one;
use doctor_toolkit::logic_graph::LogicSchema;
use doctor_toolkit::logic_graph::edit::{self, PinAt};
use doctor_toolkit::movie_subtitles;
use doctor_toolkit::resource::video::import::{AudioSource, Cut, build_from_files};
use doctor_toolkit::resource::video::{self, vp6::EncoderConfig};
use doctor_toolkit::sound_import::{self, SoundOptions, Source};
use doctor_toolkit::workspace::{FileKey, ResourceKey, Workspace};

use super::Output;
use super::create::{game_resource, input_file};
use super::edit::finish;
use crate::state::{ToolError, ToolResult, Toolkit, fail};

// ------------------------------------------------------------ parameters

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ImportFileParams {
    /// The resource to replace: a key `stream:type:ids` (also of a resource
    /// the workspace added), `<stream>#<index>`, or a one-result query.
    pub resource: String,
    /// The file (an absolute path), read by the resource's type: string
    /// table (lh2) — JSON as `export` writes it (texts by entry hash);
    /// SimGroup, metamodel, variable dictionary, parts database — the JSON
    /// of `export` (values changed in it are taken); navigation graph —
    /// its JSON; dialogue (dlg) — its JSON (the `data` part); Lua — `.lua`
    /// source (compiled for the game) or `.luac`. Textures, models, sounds
    /// and movies have tools of their own.
    pub file: String,
    /// Take the file as the resource's data as stored, any type (checked
    /// only by `validate`).
    #[serde(default)]
    pub raw: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ImportSoundParams {
    /// The sound to replace: a sound of a bank as `<sbk key>#<number>` (the
    /// numbers `export` gives its WAV files), or a streamed sound of the
    /// archives (`audiostreams\e_screen\title_screen_01.exa.snu`; `media`
    /// with `kind: sounds` lists them).
    pub target: String,
    /// The new sound (an absolute path): WAV, FLAC, Ogg Vorbis, MP3, AIFF, or
    /// any format ffmpeg reads; converted to the channels and rate of the
    /// sound it replaces.
    pub file: String,
    #[serde(flatten)]
    pub sound: SoundOptions,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ImportVideoParams {
    /// The movie to replace: `mainmenu`, `movies/en/load.vp6` (`media` lists them).
    pub movie: String,
    /// New video (an absolute path) with its sound: `.y4m`, `.avi` (Motion
    /// JPEG, no compression, VP6), a folder of numbered pictures, a game
    /// `.vp6`, `.flv` with VP6, other formats (MP4) through ffmpeg. Without
    /// it the picture stays.
    #[serde(default)]
    pub video: Option<String>,
    /// New sound track (an absolute path): WAV, FLAC, Ogg Vorbis, MP3, AIFF,
    /// or what ffmpeg reads.
    #[serde(default)]
    pub audio: Option<String>,
    /// Drop the sound track.
    #[serde(default)]
    pub no_audio: Option<bool>,
    /// Keep the sound of the replaced movie although `video` has its own.
    #[serde(default)]
    pub keep_audio: Option<bool>,
    /// VP6 quantizer 0..63 (default 52; higher is better and larger).
    #[serde(default)]
    pub quantizer: Option<u8>,
    /// New subtitles: language → SRT or WebVTT file (an absolute path). The
    /// texts of all languages need the same times.
    #[serde(default)]
    pub subtitles: std::collections::BTreeMap<String, String>,
    #[serde(flatten)]
    pub cut: Cut,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct EditSubtitleParams {
    /// The speech file of the archives (`audiostreams\b3_xxx_0\…exa.snu`;
    /// `media` with `kind: sounds` shows its subtitles), or the sound track
    /// of a cut-scene (`audiostreams\igc16\aud_igc16….exa.snu`; `cutscenes`
    /// with `stream` lists the tracks and their lines). Empty with `movie`.
    #[serde(default)]
    pub entry: String,
    /// Instead of `entry`: the movie (`fmv01`) whose subtitle `line` is
    /// retimed; `line_times` lists its lines.
    #[serde(default)]
    pub movie: Option<String>,
    /// New texts of a speech file by language column, e.g. `{"en": "Hello"}`.
    #[serde(default)]
    pub texts: std::collections::BTreeMap<String, String>,
    /// A line of a cut-scene's subtitle table to retime (its number in the
    /// list of `cutscenes`); its text is a string of the cut-scene's string
    /// table (`edit_string`).
    #[serde(default)]
    pub line: Option<usize>,
    /// With `line`: the new start in milliseconds from the start of the sound.
    #[serde(default)]
    pub start_ms: Option<u32>,
    /// With `line`: the new length in milliseconds.
    #[serde(default)]
    pub duration_ms: Option<u32>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LogicConnectParams {
    /// The sending pin: `<stream>#<resource>:<object>:<pin>`, pin names as
    /// `logic_graph` shows them (`send_2`, `on_enter`).
    pub from: String,
    /// The listening pin, written the same way.
    pub to: String,
    /// Remove the wire between the two pins instead.
    #[serde(default)]
    pub disconnect: Option<bool>,
    /// With `disconnect`: also when other wires of the message go with it
    /// (without it the call fails and names them).
    #[serde(default)]
    pub force: Option<bool>,
}

// ------------------------------------------------------------ import_file

/// The resource to write: in the game files, or added by the workspace.
pub(crate) fn target(kit: &Toolkit, ws: &Workspace, text: &str) -> ToolResult<FileTarget> {
    let text = text.trim();
    if let Ok(key) = text.parse::<ResourceKey>()
        && ws.change(&key).is_some_and(|c| c.is_added())
    {
        return Ok(FileTarget::Added(key));
    }
    let at = game_resource(kit, text)?;
    Ok(FileTarget::game(&kit.game, at.stream, at.resource)?)
}

/// `import_file`: the reading by type is the library's
/// ([`doctor_toolkit::import::file::import_file`]), shared with the editor.
pub fn import_file(kit: &Toolkit, p: ImportFileParams) -> ToolResult<Output> {
    let path = input_file(&p.file)?;
    let mut access =
        kit.write_workspace(&format!("import_file: {} into {}", p.file, p.resource))?;
    let ws = &mut access.ws;
    let t = target(kit, ws, &p.resource)?;
    let since = ws.head();
    let options = FileOptions {
        raw: p.raw.unwrap_or(false),
    };
    let done = file::import_file(&kit.game, ws, &t, &path, &options).map_err(|e| {
        // The tools that do import what this one does not.
        let text = e.to_string();
        if text.contains("have no import from a file by type") {
            ToolError(format!(
                "{text} (textures: import_texture, models: import_model, sounds: import_sound; \
                 `raw: true` takes the data as stored)"
            ))
        } else {
            ToolError(text)
        }
    })?;
    if !done.changed {
        return Ok(Output::Json(json!({
            "changed": false,
            "note": "the file gives what the resource already holds",
        })));
    }
    finish(
        ws,
        since,
        &done.label,
        json!({ "resource": done.resource, "type": done.type_tag, "notes": done.notes }),
    )
}

// ------------------------------------------------------------ sound, movies, subtitles

pub fn import_sound(kit: &Toolkit, p: ImportSoundParams) -> ToolResult<Output> {
    let path = input_file(&p.file)?;
    let source = Source::read(&path, &p.sound)?;
    let mut access = kit.write_workspace(&format!("import_sound: {}", p.target))?;
    let ws = &mut access.ws;
    let since = ws.head();
    // A bank may also be named as `<stream>#<index>#<number>`.
    let mut wanted = p.target.trim().to_owned();
    if let Some((bank, number)) = wanted.rsplit_once('#')
        && number.parse::<u32>().is_ok()
        && bank.parse::<ResourceKey>().is_err()
    {
        wanted = format!("{}#{number}", target(kit, ws, bank)?.key());
    }
    let done = sound_import::import_sound(&kit.game, ws, &wanted, &source, &p.sound)?;
    let label = done.label.clone();
    finish(ws, since, &label, serde_json::to_value(&done)?)
}

pub fn import_video(kit: &Toolkit, p: ImportVideoParams) -> ToolResult<Output> {
    // A folder is a sequence of pictures.
    let video_file = match p.video.as_deref().map(str::trim) {
        Some(v) if Path::new(v).is_dir() => Some(PathBuf::from(v)),
        Some(v) => Some(input_file(v)?),
        None => None,
    };
    let (none, keep) = (p.no_audio.unwrap_or(false), p.keep_audio.unwrap_or(false));
    let audio = match (&p.audio, none, keep) {
        (Some(a), false, false) => AudioSource::File(input_file(a)?),
        (None, true, false) => AudioSource::None,
        (None, false, true) => AudioSource::Old,
        (None, false, false) => AudioSource::Keep,
        _ => return fail("give one of `audio`, `no_audio` and `keep_audio`"),
    };
    let subtitles = movie_subtitles::read_files(
        p.subtitles
            .iter()
            .map(|(l, f)| Ok((l.clone(), input_file(f)?)))
            .collect::<ToolResult<Vec<_>>>()?,
    )?;
    let changes = video_file.is_some()
        || !matches!(audio, AudioSource::Keep | AudioSource::Old)
        || p.cut != Cut::default();
    if !changes && subtitles.is_empty() {
        return fail(
            "give `video`, `audio`, `no_audio`, `subtitles`, or what to change of the movie \
             (`start`, `end`, `normalize`…)",
        );
    }
    let movie = video::find_movie(kit.game.root(), &p.movie)?;
    let key = FileKey::loose(&movie.rel_path);
    let mut access = kit.write_workspace(&format!("import_video: {}", movie.rel_path))?;
    let ws = &mut access.ws;
    let original = ws.current_file(&kit.game, &key)?;
    let mut opts = video::BuildOptions {
        rate: None,
        encoder: EncoderConfig {
            quantizer: p.quantizer.unwrap_or(52).min(63),
            ..EncoderConfig::default()
        },
        cut: p.cut,
        progress: None,
    };
    let since = ws.head();
    if !changes {
        let done =
            movie_subtitles::import(&kit.game, ws, kit.resources(), &movie.rel_path, &subtitles)?;
        let label = done.label.clone();
        return finish(ws, since, &label, serde_json::to_value(&done)?);
    }
    let imported = build_from_files(video_file.as_deref(), &audio, &original, &mut opts)?;
    let info = video::info(&imported.movie)?;
    let label = format!("Import movie {}", movie.rel_path);
    let written = as_one(
        ws,
        |ws| {
            ws.set_file(&kit.game, &key, imported.movie, &label)?;
            (!subtitles.is_empty())
                .then(|| {
                    let index = kit.resources();
                    movie_subtitles::import(&kit.game, ws, index, &movie.rel_path, &subtitles)
                })
                .transpose()
        },
        |_| label.clone(),
    )?;
    finish(
        ws,
        since,
        &label,
        json!({
            "movie": movie.rel_path,
            "info": serde_json::to_value(&info)?,
            "warnings": imported.warnings,
            "subtitles": written,
        }),
    )
}

pub fn edit_subtitle(kit: &Toolkit, p: EditSubtitleParams) -> ToolResult<Output> {
    if let Some(movie) = p.movie.as_deref().filter(|m| !m.trim().is_empty()) {
        let (Some(line), true, true) = (p.line, p.texts.is_empty(), p.entry.is_empty()) else {
            return fail(
                "`movie` retimes one subtitle: give `line` with `start_ms` and (or) \
                 `duration_ms`; its texts are strings (edit_string, import_video)",
            );
        };
        let edit = doctor_toolkit::cutscene::ops::SubtitleEdit {
            line,
            start_ms: p.start_ms,
            duration_ms: p.duration_ms,
        };
        return super::people::retime_movie(kit, movie, &edit);
    }
    if p.entry.trim().is_empty() {
        return fail("give `entry` (a speech file or the sound of a cut-scene) or `movie`");
    }
    let key = FileKey::archive_entry(p.entry.trim());
    if let Some(line) = p.line {
        // The times of a line of a cut-scene's subtitle table.
        if !p.texts.is_empty() {
            return fail(
                "`line` retimes a subtitle of a cut-scene; its text is a string of the \
                 cut-scene's string table: change it with edit_string",
            );
        }
        let edit = doctor_toolkit::cutscene::ops::SubtitleEdit {
            line,
            start_ms: p.start_ms,
            duration_ms: p.duration_ms,
        };
        let mut access = kit.write_workspace(&format!("edit_subtitle: {}", key.name()))?;
        let ws = &mut access.ws;
        let since = ws.head();
        let what = key.name().rsplit('\\').next().unwrap_or("").to_owned();
        let done = doctor_toolkit::cutscene::ops::retime(&kit.game, ws, key.name(), &what, &edit)?;
        let label = done.label.clone();
        return finish(ws, since, &label, serde_json::to_value(&done)?);
    }
    if p.start_ms.is_some() || p.duration_ms.is_some() {
        return fail("`start_ms` and `duration_ms` need `line`: the subtitle to retime");
    }
    if p.texts.is_empty() {
        return fail(
            "give `texts` by language, e.g. {\"en\": \"Hello\"}, or `line` with `start_ms` \
             and (or) `duration_ms`",
        );
    }
    let mut access = kit.write_workspace(&format!("edit_subtitle: {}", key.name()))?;
    let ws = &mut access.ws;
    let texts: Vec<(String, String)> = p
        .texts
        .iter()
        .map(|(lang, text)| (lang.clone(), text.clone()))
        .collect();
    let label = format!(
        "Subtitle of {}",
        key.name().rsplit('\\').next().unwrap_or("")
    );
    let since = ws.head();
    doctor_toolkit::sound::set_subtitles(&kit.game, ws, &p.entry, &texts)?;
    finish(
        ws,
        since,
        &label,
        json!({ "file": key.name(), "texts": p.texts }),
    )
}

// ------------------------------------------------------------ logic

/// `<stream>#<resource>:<object>:<pin>`.
fn pin(kit: &Toolkit, text: &str) -> ToolResult<PinAt> {
    let bad = || {
        ToolError(format!(
            "`{text}`: expected <stream>#<resource>:<object>:<pin>"
        ))
    };
    let (object, pin) = text.trim().rsplit_once(':').ok_or_else(bad)?;
    let (group, object) = super::parse_object_id(kit, object)?.ok_or_else(bad)?;
    Ok(PinAt {
        group,
        object,
        pin: pin.to_owned(),
    })
}

pub fn logic_connect(kit: &Toolkit, p: LogicConnectParams) -> ToolResult<Output> {
    let disconnect = p.disconnect.unwrap_or(false);
    let mut access = kit.write_workspace(&format!("logic_connect: {} -> {}", p.from, p.to))?;
    let ws = &mut access.ws;
    let staged = kit.with_new_streams(Some(ws))?;
    let kit = staged.as_deref().unwrap_or(kit);
    let (from, to) = (pin(kit, &p.from)?, pin(kit, &p.to)?);
    let since = ws.head();
    let cut = disconnect.then_some(p.force.unwrap_or(false));
    let changes = edit::wire(&kit.game, kit.resources(), ws, &from, &to, cut)?.changes;
    if changes.is_empty() {
        return Ok(Output::Json(json!({
            "changed": false,
            "note": if disconnect { "not connected" } else { "already connected" },
        })));
    }
    let set: Vec<Value> = changes
        .iter()
        .map(|c| {
            json!({
                "object": super::object_id(kit, c.at.group, c.at.object),
                "attribute": format!(
                    "{}.{}",
                    LogicSchema::gf2().class_name(c.at.class).unwrap_or("?"),
                    c.at.index
                ),
                "value": c.value.as_ref().map(ToString::to_string),
            })
        })
        .collect();
    let label = if disconnect {
        "Disconnect logic"
    } else {
        "Connect logic"
    };
    finish(
        ws,
        since,
        label,
        json!({ "from": p.from, "to": p.to, "set": set }),
    )
}
