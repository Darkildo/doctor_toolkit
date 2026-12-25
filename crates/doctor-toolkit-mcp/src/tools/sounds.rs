//! Tools about music, sounds of levels and tables of voice lines: the
//! operations of `doctor_toolkit::{music, level_sound, voice_table}`.

use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::level_sound::{self, LevelSound};
use doctor_toolkit::music::{self, MusicAdd, MusicReplace};
use doctor_toolkit::sound_import::{SoundOptions, Source};
use doctor_toolkit::voice_table::{self, VoiceImportOptions, VoiceTableOptions};

use super::Output;
use super::assets::{paged, read_workspace};
use super::create::input_file;
use super::edit::finish;
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct MusicParams {
    /// Only lists whose name contains this text, or with a recording whose
    /// name does.
    #[serde(default)]
    pub filter: Option<String>,
    /// The music of the game without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// What to do with the music.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MusicAction {
    /// `file` instead of the recording `name`.
    #[default]
    Replace,
    /// `file` (or a recording of the game) as `name` into `list`.
    Add,
    /// The recording `name` out of `list`.
    Remove,
    /// A new radio station of `city` that plays `songs`.
    AddStation,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct EditMusicParams {
    pub action: MusicAction,
    /// Name of the recording (`corazon`).
    #[serde(default)]
    pub name: Option<String>,
    /// The sound file (an absolute path): WAV, FLAC, Ogg Vorbis, MP3, AIFF,
    /// or any format ffmpeg reads.
    #[serde(default)]
    pub file: Option<String>,
    /// The list, as `music` names it.
    #[serde(default)]
    pub list: Option<String>,
    /// Place in the list, from 1 [default: the end].
    #[serde(default)]
    pub place: Option<usize>,
    /// Volume in the list, 1 is as recorded.
    #[serde(default)]
    pub volume: Option<f64>,
    /// For music of fights: where it may change, milliseconds.
    #[serde(default)]
    pub markers: Vec<u32>,
    /// `cuba`, `mia` or `queens`.
    #[serde(default)]
    pub city: Option<String>,
    /// Recordings of the new station.
    #[serde(default)]
    pub songs: Vec<String>,
    #[serde(flatten)]
    pub sound: SoundOptions,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct VoiceTableParams {
    #[serde(flatten)]
    pub options: VoiceTableOptions,
    /// File name in the output folder [default: `voices.csv`].
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct VoiceImportParams {
    /// The table (an absolute path): a CSV with a column `line`, and `file`
    /// and (or) columns of languages (`en`, `ru`).
    pub table: String,
    #[serde(flatten)]
    pub options: VoiceImportOptions,
}

pub fn music(kit: &Toolkit, p: MusicParams) -> ToolResult<Output> {
    let ws = read_workspace(kit, p.original.unwrap_or(false))?;
    let library = music::library(&kit.game, &ws)?;
    let filter = p.filter.map(|f| f.to_lowercase());
    let shown = |id: &str, mut names: Box<dyn Iterator<Item = &str> + '_>| {
        filter.as_ref().is_none_or(|f| {
            id.to_lowercase().contains(f) || names.any(|n| n.to_lowercase().contains(f))
        })
    };
    let mut rows: Vec<Value> = Vec::new();
    for l in &library.lists {
        if shown(&l.id, Box::new(l.tracks.iter().map(|t| t.name.as_str()))) {
            rows.push(serde_json::to_value(l)?);
        }
    }
    for c in &library.cues {
        if shown(&c.id, Box::new(std::iter::once(c.name.as_str()))) {
            rows.push(serde_json::to_value(c)?);
        }
    }
    let (total, offset, rows) = paged(rows, p.offset, p.limit);
    Ok(Output::Json(json!({
        "total": total,
        "offset": offset,
        "music": rows,
        "note": "a list has `tracks`; what has `markers` instead is a piece of the music of fights",
    })))
}

pub fn edit_music(kit: &Toolkit, p: EditMusicParams) -> ToolResult<Output> {
    let source = match &p.file {
        Some(file) => Some(Source::read(&input_file(file)?, &p.sound)?),
        None => None,
    };
    let need = |value: &Option<String>, what: &str| -> ToolResult<String> {
        value
            .clone()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| ToolError(format!("give `{what}`")))
    };
    let mut access = kit.write_workspace("edit_music")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let done = match p.action {
        MusicAction::Replace => {
            let Some(source) = &source else {
                return fail("give `file`: the new recording");
            };
            let change = MusicReplace {
                track: need(&p.name, "name")?,
                markers: p.markers,
                sound: p.sound,
            };
            music::replace(&kit.game, ws, source, &change)?
        }
        MusicAction::Add => {
            let change = MusicAdd {
                list: need(&p.list, "list")?,
                name: need(&p.name, "name")?,
                place: p.place,
                volume: p.volume,
                sound: p.sound,
            };
            music::add(&kit.game, ws, source.as_ref(), &change)?
        }
        MusicAction::Remove => music::remove(
            &kit.game,
            ws,
            &need(&p.list, "list")?,
            &need(&p.name, "name")?,
        )?,
        MusicAction::AddStation => {
            music::add_station(&kit.game, ws, &need(&p.city, "city")?, &p.songs)?
        }
    };
    let label = done.label.clone();
    finish(ws, since, &label, serde_json::to_value(&done)?)
}

pub fn add_level_sound(kit: &Toolkit, p: LevelSound) -> ToolResult<Output> {
    if let Some(file) = &p.file {
        input_file(&file.display().to_string())?;
    }
    let taken = kit.object_guids();
    let mut access = kit.write_workspace(&format!("add_level_sound: {}", p.name))?;
    let ws = &mut access.ws;
    let since = ws.head();
    let done = level_sound::add(&kit.game, kit.resources(), ws, &p, &|g| taken.contains(g))?;
    let label = done.label.clone();
    finish(ws, since, &label, serde_json::to_value(&done)?)
}

pub fn voice_table(kit: &Toolkit, p: VoiceTableParams) -> ToolResult<Output> {
    let name = p.name.unwrap_or_else(|| "voices.csv".to_owned());
    let path = kit.output_path(&name)?;
    let ws = read_workspace(kit, false)?;
    let text = voice_table::export(&kit.game, &ws, &p.options)?;
    std::fs::write(&path, &text)
        .map_err(|e| ToolError(format!("cannot write {}: {e}", path.display())))?;
    Ok(Output::Json(json!({
        "file": path.display().to_string(),
        "lines": text.lines().count().saturating_sub(1),
        "next": "fill in `file` and the texts, then voice_import",
    })))
}

pub fn voice_import(kit: &Toolkit, p: VoiceImportParams) -> ToolResult<Output> {
    let table = input_file(&p.table)?;
    let text = std::fs::read_to_string(&table)
        .map_err(|e| ToolError(format!("cannot read {}: {e}", table.display())))?;
    let dir = table.parent().unwrap_or(Path::new("/")).to_owned();
    let mut access = kit.write_workspace("voice_import")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let report = voice_table::import(&kit.game, ws, &text, &dir, &p.options)?;
    match report.label.clone() {
        Some(label) => finish(ws, since, &label, serde_json::to_value(&report)?),
        None => Ok(Output::Json(json!({
            "changed": false,
            "report": report,
            "note": if report.mistakes.is_empty() {
                "nothing was changed"
            } else {
                "nothing was changed: correct the mistakes, or give `partial`"
            },
        }))),
    }
}
