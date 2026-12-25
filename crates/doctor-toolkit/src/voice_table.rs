//! Voice lines by a table, for a dub or a translation: [`export`] writes a
//! CSV with a row for every line of the game (its text and its length), the
//! translator and the actors fill in texts and files, [`import`] puts them
//! into the workspace as one operation and says what is still missing.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::external::csv;
use crate::game::GameInstance;
use crate::resource::speech;
use crate::sound::{archive_sounds, sound_info};
use crate::sound_import::{Note, SoundOptions, Source, like_snu};
use crate::workspace::{FileKey, Workspace};
use crate::{Error, Result};

/// Extensions of the recordings looked for in the folder, best first.
const EXTENSIONS: [&str; 7] = ["wav", "flac", "aiff", "aif", "ogg", "mp3", "m4a"];
/// A line this much longer than the old one is reported.
const LONGER: f64 = 1.25;

fn invalid<T>(text: impl Into<String>) -> Result<T> {
    Err(Error::InvalidArgument(text.into()))
}

/// Which lines go into the table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct VoiceTableOptions {
    /// Only lines whose file name contains this text (`mob3` is a voice,
    /// `0001806` a line).
    pub filter: Option<String>,
    /// Subtitle columns (`en`, `ru`) [default: `en`].
    pub languages: Vec<String>,
}

/// A voice line of the game.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VoiceRow {
    /// `d_mob3_xxx_0001806`.
    pub line: String,
    /// The voice: `mob3`.
    pub voice: String,
    pub seconds: f64,
    /// `(language, text)` as asked.
    pub texts: Vec<(String, String)>,
}

/// Every file of speech: line name → entries of the archives. A line has one
/// for each language it was recorded in.
fn speech_files(game: &GameInstance, ws: &Workspace) -> Result<HashMap<String, Vec<String>>> {
    let mut names: BTreeSet<String> = archive_sounds(game.root(), None)?
        .into_iter()
        .map(|s| s.name.to_ascii_lowercase().replace('/', "\\"))
        .collect();
    names.extend(ws.file_changes().filter_map(|c| match &c.key {
        FileKey::Archive(name) => Some(name.clone()),
        _ => None,
    }));
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for name in names {
        let line = line_of(&name);
        if line.starts_with("d_") {
            out.entry(line).or_default().push(name);
        }
    }
    Ok(out)
}

/// `d_mob3_xxx_0001806` of any path or file name of the line.
fn line_of(name: &str) -> String {
    crate::stream_bank::stem(name).to_ascii_lowercase()
}

/// The voice lines of the game with the changes of the workspace.
pub fn lines(
    game: &GameInstance,
    ws: &Workspace,
    options: &VoiceTableOptions,
) -> Result<Vec<VoiceRow>> {
    let filter = options.filter.as_ref().map(|f| f.trim().to_lowercase());
    let languages = languages(&options.languages)?;
    let mut files: Vec<(String, String)> = speech_files(game, ws)?
        .into_iter()
        .filter(|(line, _)| filter.as_ref().is_none_or(|f| line.contains(f)))
        .map(|(line, mut names)| (line, names.swap_remove(0)))
        .collect();
    files.sort();
    files
        .par_iter()
        .map(|(line, entry)| {
            let data = ws.current_file(game, &FileKey::archive_entry(entry))?;
            let info = sound_info(&data)?;
            let subtitles = info.subtitles.unwrap_or_default();
            let text = |code: &str| {
                subtitles
                    .iter()
                    .find(|(l, _)| l.eq_ignore_ascii_case(code))
                    .map(|(_, t)| t.clone())
                    .unwrap_or_default()
            };
            Ok(VoiceRow {
                line: line.clone(),
                voice: line.split('_').nth(1).unwrap_or_default().to_owned(),
                seconds: (info.seconds * 100.0).round() / 100.0,
                texts: languages.iter().map(|l| (l.clone(), text(l))).collect(),
            })
        })
        .collect()
}

fn languages(asked: &[String]) -> Result<Vec<String>> {
    if asked.is_empty() {
        return Ok(vec!["en".to_owned()]);
    }
    asked
        .iter()
        .map(|l| {
            let code = l.trim().to_ascii_lowercase();
            if speech::LANGUAGES
                .iter()
                .any(|k| k.eq_ignore_ascii_case(&code))
            {
                Ok(code)
            } else {
                invalid(format!(
                    "no language {l}: the speech files have {}",
                    speech::LANGUAGES.join(" ").to_lowercase()
                ))
            }
        })
        .collect()
}

/// The table of the lines as CSV: `line`, `voice`, `seconds`, `file` (empty,
/// for the recording) and the texts.
pub fn export(game: &GameInstance, ws: &Workspace, options: &VoiceTableOptions) -> Result<String> {
    let rows = lines(game, ws, options)?;
    let languages = languages(&options.languages)?;
    // Spreadsheets take the file for UTF-8 by its mark.
    let mut out = String::from('\u{feff}');
    let header = ["line", "voice", "seconds", "file"];
    csv::write_row(
        &mut out,
        header
            .into_iter()
            .chain(languages.iter().map(String::as_str)),
    );
    for row in rows {
        let seconds = row.seconds.to_string();
        csv::write_row(
            &mut out,
            [row.line.as_str(), &row.voice, &seconds, ""]
                .into_iter()
                .chain(row.texts.iter().map(|(_, t)| t.as_str())),
        );
    }
    Ok(out)
}

/// How the table is put into the workspace.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct VoiceImportOptions {
    /// The folder of the recordings (an absolute path) [default: that of the
    /// table]. A row without a file takes `<line>.wav` (or `.flac`, `.ogg`,
    /// `.mp3`, …) of it.
    pub folder: Option<PathBuf>,
    /// Only report, change nothing.
    pub check: bool,
    /// Take the good rows although others have mistakes.
    pub partial: bool,
    /// Loudness and cutting of every recording; without `normalize` a line
    /// becomes as loud as the one it replaces (`none` leaves it).
    #[serde(flatten)]
    pub sound: SoundOptions,
}

/// A line that got a recording.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordedLine {
    pub line: String,
    pub file: String,
    pub seconds: f64,
    pub old_seconds: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
}

/// A row with a mistake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BadRow {
    pub line: String,
    pub why: String,
}

/// What [`import`] did and what is missing.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct VoiceReport {
    /// Label of the operation; `None` when nothing was changed.
    pub label: Option<String>,
    pub rows: usize,
    pub recorded: Vec<RecordedLine>,
    /// Lines whose subtitles were changed.
    pub texts: Vec<String>,
    /// Rows without a recording.
    pub without_recording: Vec<String>,
    /// Rows without a text in a language of the table: `line (ru)`.
    pub without_text: Vec<String>,
    /// Lines of the game of the same voices that are not in the table.
    pub not_in_table: Vec<String>,
    /// Lines more than a quarter longer than they were: what waits for
    /// their end waits longer.
    pub longer: Vec<String>,
    /// Sound files of the folder no row takes.
    pub unused_files: Vec<String>,
    /// Columns that mean nothing here.
    pub ignored_columns: Vec<String>,
    pub mistakes: Vec<BadRow>,
}

struct Row {
    line: String,
    file: Option<PathBuf>,
    texts: Vec<(String, String)>,
}

/// Reads the table; mistakes of single rows go into the report.
fn read(text: &str, folder: &Path, report: &mut VoiceReport) -> Result<Vec<Row>> {
    let mut rows = csv::parse(text)?.into_iter();
    let header: Vec<String> = rows
        .next()
        .unwrap_or_default()
        .iter()
        .map(|c| c.trim().to_ascii_lowercase())
        .collect();
    let column = |name: &str| header.iter().position(|c| c == name);
    let Some(line_at) = column("line") else {
        return invalid("the table has no column `line` (its first row names the columns)");
    };
    let file_at = column("file");
    let languages: Vec<(usize, String)> = header
        .iter()
        .enumerate()
        .filter(|(_, c)| speech::LANGUAGES.iter().any(|l| l.eq_ignore_ascii_case(c)))
        .map(|(i, c)| (i, c.clone()))
        .collect();
    report.ignored_columns = header
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            !["line", "voice", "seconds", "file", ""].contains(&c.as_str())
                && !languages.iter().any(|(l, _)| l == i)
        })
        .map(|(_, c)| c.clone())
        .collect();
    let mut out: Vec<Row> = Vec::new();
    let mut seen = HashMap::new();
    for cells in rows {
        let cell = |i: usize| cells.get(i).map_or("", |c| c.trim());
        if cells.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        report.rows += 1;
        let line = line_of(cell(line_at));
        if line.is_empty() {
            report.mistakes.push(BadRow {
                line,
                why: format!("row {} names no line", report.rows + 1),
            });
            continue;
        }
        if seen.insert(line.clone(), ()).is_some() {
            report.mistakes.push(BadRow {
                line,
                why: "the line is in the table twice".into(),
            });
            continue;
        }
        let named = file_at.map_or("", cell);
        let file = if named.is_empty() {
            EXTENSIONS
                .iter()
                .map(|e| folder.join(format!("{line}.{e}")))
                .find(|p| p.is_file())
        } else {
            let path = folder.join(named.replace('\\', "/"));
            if !path.is_file() {
                report.mistakes.push(BadRow {
                    line,
                    why: format!("there is no file {}", path.display()),
                });
                continue;
            }
            Some(path)
        };
        let mut texts = Vec::new();
        for (i, language) in &languages {
            if cell(*i).is_empty() {
                report.without_text.push(format!("{line} ({language})"));
            } else {
                texts.push((language.clone(), cells[*i].clone()));
            }
        }
        out.push(Row { line, file, texts });
    }
    Ok(out)
}

/// The new data of an entry of a row; `None` when nothing changes.
struct Done {
    recorded: Option<RecordedLine>,
    texts: bool,
    files: Vec<(FileKey, Vec<u8>)>,
}

fn make(
    game: &GameInstance,
    ws: &Workspace,
    row: &Row,
    entries: &[String],
    sound: &SoundOptions,
) -> Result<Done> {
    let mut done = Done {
        recorded: None,
        texts: false,
        files: Vec::new(),
    };
    let source = row
        .file
        .as_deref()
        .map(|path| Source::read(path, sound))
        .transpose()?;
    for entry in entries {
        let key = FileKey::archive_entry(entry);
        let old = ws.current_file(game, &key)?;
        let mut data = old.clone();
        if let (Some(source), Some(path)) = (&source, &row.file) {
            let (new, prepared) = like_snu(&old, source, sound)?;
            data = new;
            done.recorded = Some(RecordedLine {
                line: row.line.clone(),
                file: path.display().to_string(),
                seconds: prepared.report.seconds,
                old_seconds: prepared.report.old_seconds.unwrap_or(0.0),
                notes: prepared.notes,
            });
        }
        if !row.texts.is_empty() {
            let Some(mut table) = speech::subtitles(&data)? else {
                return invalid("the line has no subtitles");
            };
            let mut changed = false;
            for (language, text) in &row.texts {
                let cell = speech::language_column(&table, language)
                    .and_then(|c| table.strings[c].first_mut())
                    .ok_or_else(|| {
                        Error::InvalidArgument(format!("the line has no `{language}` subtitle"))
                    })?;
                if cell != text {
                    cell.clone_from(text);
                    changed = true;
                }
            }
            if changed {
                data = speech::with_subtitles(&data, &table)?;
                done.texts = true;
            }
        }
        if data != old {
            done.files.push((key, data));
        }
    }
    Ok(done)
}

/// Puts the table `text` (of a file in `dir`) into the workspace: one
/// undoable operation. With mistakes in the table nothing is changed, unless
/// `partial` says so; what is missing is no mistake.
pub fn import(
    game: &GameInstance,
    ws: &mut Workspace,
    text: &str,
    dir: &Path,
    options: &VoiceImportOptions,
) -> Result<VoiceReport> {
    let mut report = VoiceReport::default();
    let folder = options.folder.clone().unwrap_or_else(|| dir.to_owned());
    if !folder.is_dir() {
        return invalid(format!("there is no folder {}", folder.display()));
    }
    let mut sound = options.sound.clone();
    if sound.looped.is_some() || sound.loop_end.is_some() || !sound.pair_files.is_empty() {
        return invalid("voice lines have no loops and no pairs of channels");
    }
    sound.normalize.get_or_insert_with(|| "like".to_owned());
    let files = speech_files(game, ws)?;
    let mut rows = read(text, &folder, &mut report)?;
    rows.retain(|row| {
        let known = files.contains_key(&row.line);
        if !known {
            report.mistakes.push(BadRow {
                line: row.line.clone(),
                why: "the game has no such line".into(),
            });
        }
        known
    });
    missing(&files, &rows, &folder, &mut report)?;

    // The heavy part, in portions: encoded sounds go to the store at once.
    let mut problems = Vec::new();
    let head = ws.head();
    let label = format!("Voice table: {} line(s)", rows.len());
    for part in rows.chunks(64) {
        let reader: &Workspace = ws;
        let made: Vec<(String, Result<Done>)> = part
            .par_iter()
            .map(|row| {
                let entries = &files[&row.line];
                (row.line.clone(), make(game, reader, row, entries, &sound))
            })
            .collect();
        let mut new = Vec::new();
        for (line, result) in made {
            match result {
                Ok(done) => {
                    if done.texts {
                        report.texts.push(line);
                    }
                    if let Some(recorded) = done.recorded {
                        if recorded.seconds > recorded.old_seconds * LONGER {
                            report.longer.push(format!(
                                "{}: {:.1} s, was {:.1} s",
                                recorded.line, recorded.seconds, recorded.old_seconds
                            ));
                        }
                        report.recorded.push(recorded);
                    }
                    new.extend(done.files.into_iter().map(Ok));
                }
                Err(e) => problems.push(BadRow {
                    line,
                    why: e.to_string(),
                }),
            }
        }
        if !options.check
            && !new.is_empty()
            && let Err(e) = ws.set_files(game, new, &label)
        {
            if ws.head() > head {
                ws.rollback(head)?;
            }
            return Err(e);
        }
    }
    report.mistakes.extend(problems);
    let refused = !report.mistakes.is_empty() && !options.partial;
    if ws.head() > head {
        if refused {
            ws.rollback(head)?;
        } else {
            if ws.head() > head + 1 {
                ws.squash(head, &label)?;
            }
            report.label = Some(label);
        }
    }
    Ok(report)
}

/// What the table and the folder lack.
fn missing(
    files: &HashMap<String, Vec<String>>,
    rows: &[Row],
    folder: &Path,
    report: &mut VoiceReport,
) -> Result<()> {
    let voice = |line: &str| line.split('_').nth(1).unwrap_or_default().to_owned();
    let mut listed = BTreeSet::new();
    let mut voices = BTreeSet::new();
    let mut used = BTreeSet::new();
    for row in rows {
        listed.insert(row.line.as_str());
        voices.insert(voice(&row.line));
        match &row.file {
            Some(path) => {
                used.insert(path.clone());
            }
            None => report.without_recording.push(row.line.clone()),
        }
    }
    report.not_in_table = files
        .keys()
        .filter(|l| !listed.contains(l.as_str()) && voices.contains(&voice(l)))
        .cloned()
        .collect();
    report.not_in_table.sort();
    for entry in std::fs::read_dir(folder).map_err(|e| Error::io(folder, e))? {
        let path = entry.map_err(|e| Error::io(folder, e))?.path();
        let sound = path.extension().is_some_and(|e| {
            EXTENSIONS
                .iter()
                .any(|k| e.to_string_lossy().eq_ignore_ascii_case(k))
        });
        if sound && !used.contains(&path) {
            let name = path.file_name().unwrap_or_default();
            report
                .unused_files
                .push(name.to_string_lossy().into_owned());
        }
    }
    report.unused_files.sort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as mini;

    const TABLE: &str = "line;file;en;notes\nd_one;take.wav;New words.;x\n";

    /// The table of the game goes out, a filled one comes back: the sound
    /// and the texts are one operation, what is missing is named.
    #[test]
    fn a_table_goes_out_and_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        mini::write_sound(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let table = export(&game, &ws, &VoiceTableOptions::default()).unwrap();
        let rows = csv::parse(&table).unwrap();
        assert_eq!(rows[0], ["line", "voice", "seconds", "file", "en"]);
        assert_eq!(rows[1], ["d_one", "one", "0.5", "", "Hello there."]);
        assert_eq!(rows.len(), 2);

        let takes = tempfile::tempdir().unwrap();
        let pcm = mini::tone(0.9, 48_000);
        let wav = crate::resource::audio::wav(&pcm.samples, pcm.channels, pcm.sample_rate);
        for name in ["take.wav", "other.wav"] {
            std::fs::write(takes.path().join(name), &wav).unwrap();
        }
        let options = VoiceImportOptions {
            check: true,
            ..Default::default()
        };
        let report = import(&game, &mut ws, TABLE, takes.path(), &options).unwrap();
        assert_eq!((ws.head(), &report.label), (0, &None), "only a check");
        assert_eq!(report.recorded.len(), 1);

        let options = VoiceImportOptions::default();
        let report = import(&game, &mut ws, TABLE, takes.path(), &options).unwrap();
        assert_eq!(ws.head(), 1);
        assert_eq!(report.texts, ["d_one"]);
        assert_eq!(report.longer.len(), 1);
        assert_eq!(report.unused_files, ["other.wav"]);
        assert_eq!(report.ignored_columns, ["notes"]);
        let now = lines(&game, &ws, &VoiceTableOptions::default()).unwrap();
        assert_eq!(
            (now[0].seconds, now[0].texts[0].1.as_str()),
            (0.9, "New words.")
        );

        // A mistake stops the whole table, unless told otherwise.
        let bad = "line,en\nd_one,Other.\nd_none,Text.\n";
        let report = import(&game, &mut ws, bad, takes.path(), &options).unwrap();
        assert_eq!(
            (report.label, report.mistakes.len(), ws.head()),
            (None, 1, 1)
        );
        let partial = VoiceImportOptions {
            partial: true,
            ..Default::default()
        };
        let report = import(&game, &mut ws, bad, takes.path(), &partial).unwrap();
        assert_eq!((report.texts.len(), ws.head()), (1, 2));
        assert_eq!(report.without_recording, ["d_one"]);
    }
}
