//! Subtitles of the movies (`movies/**/*.vp6`).
//!
//! The times are in resources `tob` of `gf2/globals_global`, the texts in the
//! string tables. When a movie starts, the game looks for the table whose
//! hash is that of the movie's file name (`0x00816820`, `0x008167E0`), shows
//! its groups `titles` and `subtitles` (`0x00814B10`), and shows nothing when
//! there is none: a movie gets subtitles by getting a table. The file name is
//! all the game knows, so the movies of all languages with one name share a
//! table, and the text comes from the table of the chosen language.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::container::ustream::ResourceHeader;
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::{sdbm, string_id};
use crate::level::edit::as_one;
use crate::resource::lh2::StringTable;
use crate::resource::tob::{TYPE_TOB, Tob, TobEntry, TobGroup};
use crate::text::{self, FontCoverage, NewString, StringEdit};
use crate::voice::GLOBAL_STREAM;
use crate::workspace::{NewResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result};

const GROUP: &str = "subtitles";

fn invalid<T>(text: impl Into<String>) -> Result<T> {
    Err(Error::InvalidArgument(text.into()))
}

/// A text with its time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TimedText {
    pub start_ms: u32,
    pub duration_ms: u32,
    pub text: String,
}

/// Reads a subtitle file: SRT or WebVTT. Marks of italics and colours are
/// left out: the game shows plain text.
pub fn parse_subtitles(text: &str) -> Result<Vec<TimedText>> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut out: Vec<TimedText> = Vec::new();
    let mut lines = text.lines().enumerate().peekable();
    while let Some((n, line)) = lines.next() {
        let Some((from, to)) = line.split_once("-->") else {
            continue;
        };
        let time = |t: &str| {
            // WebVTT puts the place of the text after the time.
            milliseconds(t.split_whitespace().next().unwrap_or("")).ok_or_else(|| {
                Error::InvalidArgument(format!("line {}: `{}` is not a time", n + 1, t.trim()))
            })
        };
        let (from, to) = (time(from)?, time(to)?);
        if to <= from {
            return invalid(format!("line {}: the text ends before it starts", n + 1));
        }
        let mut words = Vec::new();
        while let Some((_, line)) = lines.next_if(|(_, l)| !l.trim().is_empty()) {
            words.push(plain(line));
        }
        let text = words.join("\n").trim().to_owned();
        if !text.is_empty() {
            out.push(TimedText {
                start_ms: from,
                duration_ms: to - from,
                text,
            });
        }
    }
    if out.is_empty() {
        return invalid("no subtitles found: give an SRT or WebVTT file (`00:00:01,000 --> …`)");
    }
    out.sort_by_key(|t| t.start_ms);
    Ok(out)
}

/// `00:01:02,500`, `01:02.500`.
fn milliseconds(text: &str) -> Option<u32> {
    let (clock, part) = text.split_once([',', '.']).unwrap_or((text, "0"));
    let mut seconds = 0u32;
    for piece in clock.split(':') {
        seconds = seconds
            .checked_mul(60)?
            .checked_add(piece.parse::<u32>().ok()?)?;
    }
    if !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ms: u32 = format!("{part:0<3}")[..3].parse().ok()?;
    seconds.checked_mul(1000)?.checked_add(ms)
}

/// A line without `<i>` and `{\an8}`.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line.trim();
    while let Some(at) = rest.find(['<', '{']) {
        let close = if rest[at..].starts_with('<') {
            '>'
        } else {
            '}'
        };
        let tag =
            rest[at + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/\\".contains(c));
        let Some(end) = rest[at..].find(close).filter(|_| tag) else {
            out.push_str(&rest[..=at]);
            rest = &rest[at + 1..];
            continue;
        };
        out.push_str(&rest[..at]);
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    out
}

/// The name the game looks for: `fmv01` of `movies/en/FMV01.vp6`.
pub fn movie_name(movie: &str) -> String {
    let file = movie.trim().rsplit(['/', '\\']).next().unwrap_or(movie);
    file.split('.').next().unwrap_or(file).to_ascii_lowercase()
}

/// A subtitle of a movie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MovieLine {
    pub start_ms: u32,
    pub duration_ms: u32,
    /// Hash of the string.
    pub string: String,
    /// Text by language.
    pub texts: BTreeMap<String, String>,
}

/// Where the table of a movie is.
enum Place {
    /// Stream and resource of the game.
    Game(usize, usize),
    Added(ResourceKey),
}

fn find(game: &GameInstance, ws: &Workspace, name: &str) -> Result<Option<(Place, Tob)>> {
    let hash = sdbm(name.as_bytes());
    for change in ws.changes() {
        if change.key.type_id == TYPE_TOB
            && change.is_added()
            && let Some(data) = ws.data(&change.key)?
        {
            let tob = Tob::parse(&data)?;
            if tob.movie_hash == hash {
                return Ok(Some((Place::Added(change.key.clone()), tob)));
            }
        }
    }
    for (_, s, r) in crate::voice::locate_kept(game, ws, &[TYPE_TOB]) {
        let tob = Tob::parse(&ws.current_data(game, s, r)?)?;
        if tob.movie_hash == hash {
            return Ok(Some((Place::Game(s, r), tob)));
        }
    }
    Ok(None)
}

/// The subtitles of the movie `movie` with the texts of every language;
/// empty when it has none.
pub fn read(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    movie: &str,
) -> Result<Vec<MovieLine>> {
    let Some((_, tob)) = find(game, ws, &movie_name(movie))? else {
        return Ok(Vec::new());
    };
    let mut lines: Vec<MovieLine> = tob
        .groups
        .iter()
        .filter(|g| g.name == Some(GROUP))
        .flat_map(|g| &g.entries)
        .map(|e| MovieLine {
            start_ms: e.start_ms,
            duration_ms: e.duration_ms,
            string: format!("{:08x}", e.string),
            texts: BTreeMap::new(),
        })
        .collect();
    for t in text::language_tables(game, index)? {
        let table = StringTable::parse(&ws.current_data(game, t.stream, t.resource)?)?;
        let language = t.language.unwrap_or_default();
        for line in &mut lines {
            let hash = u32::from_str_radix(&line.string, 16).expect("written above");
            if let Some(at) = table.find(hash)
                && let Some(text) = table.strings.first().and_then(|c| c.get(at))
            {
                line.texts.insert(language.clone(), text.clone());
            }
        }
    }
    Ok(lines)
}

/// What [`import`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportedSubtitles {
    pub label: String,
    /// The name the game finds them by.
    pub movie: String,
    pub lines: usize,
    /// The movie had none.
    pub new: bool,
    pub warnings: Vec<String>,
    /// What `apply` writes.
    pub streams: Vec<String>,
}

/// Gives a movie new subtitles: one undoable operation. The first language
/// sets the times; a language that is not given shows the first one's text,
/// or keeps its own when an earlier import gave it one.
pub fn import(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    movie: &str,
    files: &[(String, Vec<TimedText>)],
) -> Result<ImportedSubtitles> {
    let name = movie_name(movie);
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return invalid(format!("`{movie}` is not a movie of the game"));
    }
    let Some((_, first)) = files.first() else {
        return invalid("give at least one subtitle file");
    };
    let tables = text::language_tables(game, index)?;
    let mut warnings = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (language, lines) in files {
        let known = |l: &str| l.eq_ignore_ascii_case(language);
        if !tables
            .iter()
            .any(|t| t.language.as_deref().is_some_and(known))
        {
            let codes: Vec<&str> = tables
                .iter()
                .filter_map(|t| t.language.as_deref())
                .collect();
            return invalid(format!(
                "the game has no language `{language}`: give {}",
                codes.join(", ")
            ));
        }
        if seen.iter().any(|s| known(s)) {
            return invalid(format!("the language `{language}` is given twice"));
        }
        seen.push(language.clone());
        if lines.len() != first.len() {
            return invalid(format!(
                "`{language}` has {} subtitles, `{}` has {}: the times are common to all \
                 languages, so every file needs the same subtitles in the same order",
                lines.len(),
                files[0].0,
                first.len()
            ));
        }
    }
    let news: Vec<NewString> = first
        .iter()
        .enumerate()
        .map(|(i, line)| NewString {
            name: format!("dtk_{name}_{:03}", i + 1),
            text: line.text.clone(),
            translations: files[1..]
                .iter()
                .map(|(l, lines)| (l.clone(), lines[i].text.clone()))
                .collect(),
        })
        .collect();
    let texts = files.iter().flat_map(|(_, l)| l).map(|l| l.text.as_str());
    if !texts.clone().all(str::is_ascii) {
        warnings.extend(FontCoverage::read(game, ws, index).warning(texts));
    }
    if first
        .windows(2)
        .any(|w| w[0].start_ms + w[0].duration_ms > w[1].start_ms)
    {
        warnings
            .push("some subtitles overlap: how the game shows two at once was not checked".into());
    }

    let global = game
        .find_stream(GLOBAL_STREAM)
        .ok_or_else(|| Error::InvalidArgument(format!("the game has no stream {GLOBAL_STREAM}")))?;
    let old = find(game, ws, &name)?;
    let new = old.is_none();
    let label = format!("Subtitles of the movie {name}");
    let (place, mut tob) = match old {
        Some((place, tob)) => (Some(place), tob),
        None => (
            None,
            Tob {
                version: 1,
                movie_hash: sdbm(name.as_bytes()),
                groups: Vec::new(),
            },
        ),
    };
    let entries = first
        .iter()
        .zip(&news)
        .map(|(line, s)| TobEntry {
            string: string_id(&s.name),
            start_ms: line.start_ms,
            duration_ms: line.duration_ms,
        })
        .collect();
    match tob.groups.iter_mut().find(|g| g.name == Some(GROUP)) {
        Some(group) => group.entries = entries,
        None => tob.groups.push(TobGroup {
            name_hash: sdbm(GROUP.as_bytes()),
            name: Some(GROUP),
            entries,
        }),
    }
    let data = tob.to_bytes();

    as_one(
        ws,
        |ws| {
            // Strings of an earlier import get the new texts.
            let mut known = Vec::new();
            // Their texts so far, by table.
            let mut before: Vec<BTreeMap<u32, String>> = Vec::new();
            for t in &tables {
                let table = StringTable::parse(&ws.current_data(game, t.stream, t.resource)?)?;
                let texts: BTreeMap<u32, String> = (news.iter())
                    .filter_map(|n| {
                        let hash = string_id(&n.name);
                        let at = table.find(hash)?;
                        Some((hash, table.strings.first()?.get(at)?.clone()))
                    })
                    .collect();
                known.extend(texts.keys().copied());
                before.push(texts);
            }
            let is = |t: &text::TableRef, l: &str| {
                t.language
                    .as_deref()
                    .is_some_and(|k| k.eq_ignore_ascii_case(l))
            };
            let main = tables.iter().position(|t| is(t, &files[0].0));
            let (old, fresh): (Vec<NewString>, Vec<NewString>) = news
                .iter()
                .cloned()
                .partition(|n| known.contains(&string_id(&n.name)));
            if !fresh.is_empty() {
                text::plan_add_all(game, ws, index, &tables, &fresh)?.commit(ws, game)?;
            }
            if !old.is_empty() {
                // One table for each language: its columns get its text.
                for (i, t) in tables.iter().enumerate() {
                    let given = files.iter().any(|(l, _)| is(t, l));
                    let edits: Vec<StringEdit> = old
                        .iter()
                        .filter(|n| {
                            // A translation of its own stays.
                            let hash = string_id(&n.name);
                            let main = main.and_then(|m| before[m].get(&hash));
                            given || before[i].get(&hash) == main
                        })
                        .map(|n| StringEdit {
                            hash: string_id(&n.name),
                            text: (n.translations.iter())
                                .find(|(l, _)| is(t, l))
                                .map_or(&n.text, |(_, t)| t)
                                .clone(),
                            language: None,
                        })
                        .collect();
                    if edits.is_empty() {
                        continue;
                    }
                    text::plan_edits(game, ws, std::slice::from_ref(t), &edits)?
                        .commit(ws, game)?;
                }
            }
            match &place {
                Some(Place::Game(s, r)) => {
                    ws.set_resource(game, *s, *r, data.clone(), &label)?;
                }
                Some(Place::Added(key)) => {
                    ws.change_resources_and_added(
                        game,
                        &label,
                        &[],
                        &[],
                        &[(key.clone(), Some(data.clone()))],
                    )?;
                }
                None => {
                    ws.add_resources(game, &label, &[new_table(game, global, &name, &data)?])?;
                }
            }
            let mut streams: Vec<String> = tables
                .iter()
                .map(|t| game.streams()[t.stream].stream_name())
                .chain([game.streams()[global].stream_name()])
                .collect();
            streams.sort();
            streams.dedup();
            Ok(ImportedSubtitles {
                label: label.clone(),
                movie: name.clone(),
                lines: first.len(),
                new,
                warnings: warnings.clone(),
                streams,
            })
        },
        |_| label.clone(),
    )
}

/// Moves the borders of one subtitle of a movie, every language at once:
/// one operation, whose label is returned. The lines stay sorted by their
/// start.
pub fn retime(
    game: &GameInstance,
    ws: &mut Workspace,
    movie: &str,
    edit: &crate::cutscene::ops::SubtitleEdit,
) -> Result<String> {
    if edit.start_ms.is_none() && edit.duration_ms.is_none() {
        return invalid("give the new start or length of the line");
    }
    let name = movie_name(movie);
    let Some((place, mut tob)) = find(game, ws, &name)? else {
        return invalid(format!("the movie `{name}` has no subtitles"));
    };
    // The line as `read` numbers them: over all groups of subtitles.
    let mut at = edit.line;
    let group = tob
        .groups
        .iter_mut()
        .filter(|g| g.name == Some(GROUP))
        .find(|g| {
            let here = at < g.entries.len();
            if !here {
                at -= g.entries.len();
            }
            here
        });
    let Some(group) = group else {
        return invalid(format!("the movie `{name}` has no subtitle {}", edit.line));
    };
    let entry = &mut group.entries[at];
    entry.start_ms = edit.start_ms.unwrap_or(entry.start_ms);
    entry.duration_ms = edit.duration_ms.unwrap_or(entry.duration_ms);
    let label = format!(
        "Subtitle {} of the movie {name} at {:.3} s for {:.3} s",
        edit.line,
        entry.start_ms as f32 / 1000.0,
        entry.duration_ms as f32 / 1000.0
    );
    group.entries.sort_by_key(|e| e.start_ms);
    let data = tob.to_bytes();
    match place {
        Place::Game(s, r) => {
            ws.set_resource(game, s, r, data, &label)?;
        }
        Place::Added(key) => {
            ws.change_resources_and_added(game, &label, &[], &[], &[(key, Some(data))])?;
        }
    }
    Ok(label)
}

/// The table of a movie that had none, beside the others.
fn new_table(
    game: &GameInstance,
    stream: usize,
    name: &str,
    data: &[u8],
) -> Result<NewResourceEdit> {
    let file = game.open_stream(stream)?;
    let like = file
        .layout()
        .resources
        .iter()
        .map(|r| r.header)
        .find(|h| h.type_id == TYPE_TOB)
        .ok_or_else(|| {
            Error::InvalidArgument(format!(
                "{GLOBAL_STREAM} has no subtitle tables to go beside"
            ))
        })?;
    Ok(NewResourceEdit {
        stream: game.streams()[stream].stream_name(),
        header: ResourceHeader {
            ids: [string_id(&format!("dtk_subtitles_{name}")); 4],
            data_size: data.len() as u32,
            ..like
        },
        data: data.to_vec(),
        storage: StorageChoice::Keep,
        before: None,
    })
}

/// Subtitles as an SRT file.
pub fn to_srt(lines: &[TimedText]) -> String {
    let time = |ms: u32| {
        let s = ms / 1000;
        format!(
            "{:02}:{:02}:{:02},{:03}",
            s / 3600,
            s / 60 % 60,
            s % 60,
            ms % 1000
        )
    };
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            time(line.start_ms),
            time(line.start_ms + line.duration_ms),
            line.text
        ));
    }
    out
}

/// Reads the files `(language, path)` for [`import`].
pub fn read_files(
    files: impl IntoIterator<Item = (String, std::path::PathBuf)>,
) -> Result<Vec<(String, Vec<TimedText>)>> {
    files
        .into_iter()
        .map(|(language, path)| {
            let data = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
            let text = String::from_utf8(data).map_err(|_| {
                Error::InvalidArgument(format!(
                    "{}: the text is not UTF-8; save it as UTF-8",
                    path.display()
                ))
            })?;
            let lines = parse_subtitles(&text)
                .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))?;
            Ok((language, lines))
        })
        .collect()
}

/// The lines of one language, for [`to_srt`].
pub fn of_language(lines: &[MovieLine], language: &str) -> Vec<TimedText> {
    lines
        .iter()
        .filter_map(|l| {
            let text = l
                .texts
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(language))?
                .1;
            Some(TimedText {
                start_ms: l.start_ms,
                duration_ms: l.duration_ms,
                text: text.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_and_vtt_are_read() {
        let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hello</i>,\r\nworld\r\n\r\n\
                   2\r\n00:01:00,5 --> 00:01:02,000\r\n{\\an8}2 < 3\r\n";
        let lines = parse_subtitles(srt).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "Hello,\nworld");
        assert_eq!((lines[0].start_ms, lines[0].duration_ms), (1000, 1500));
        assert_eq!((lines[1].start_ms, &*lines[1].text), (60_500, "2 < 3"));
        assert_eq!(parse_subtitles(&to_srt(&lines)).unwrap(), lines);
        let vtt = "WEBVTT\n\n00:05.250 --> 00:06.000 align:start\nHi\n";
        let lines = parse_subtitles(vtt).unwrap();
        assert_eq!((lines[0].start_ms, lines[0].duration_ms), (5250, 750));
        for bad in ["", "1\n00:00:02,000 --> 00:00:01,000\nx\n", "x --> y\nz"] {
            assert!(parse_subtitles(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_movie_is_known_by_its_file_name() {
        assert_eq!(movie_name("movies/en/FMV01.vp6"), "fmv01");
        assert_eq!(movie_name("attract"), "attract");
    }

    #[test]
    fn a_movie_gets_subtitles_in_every_language() {
        use crate::testing as mini;
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        mini::write_languages(dir.path()).unwrap();
        mini::write_extra_streams(dir.path()).unwrap();
        mini::write_music(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let (index, _) = game.build_index(|_| {});
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let line = |from, text: &str| TimedText {
            start_ms: from,
            duration_ms: 500,
            text: text.into(),
        };
        // fmv01 has a table with a title, attract has none.
        for (movie, new) in [("movies/en/FMV01.vp6", false), ("attract", true)] {
            let head = ws.head();
            let one = vec![("en".to_owned(), vec![line(0, "One"), line(900, "Two")])];
            let done = import(&game, &mut ws, &index, movie, &one).unwrap();
            assert_eq!((done.lines, done.new), (2, new));
            assert_eq!(ws.head(), head + 1, "one operation");
            let lines = read(&game, &ws, &index, movie).unwrap();
            assert_eq!(of_language(&lines, "EN"), one[0].1);
            // Again, with a text more.
            let two = vec![(
                "en".to_owned(),
                vec![line(0, "First"), line(900, "Two"), line(2000, "Three")],
            )];
            let done = import(&game, &mut ws, &index, movie, &two).unwrap();
            assert!(!done.new);
            let lines = read(&game, &ws, &index, movie).unwrap();
            assert_eq!(of_language(&lines, "en"), two[0].1);
            // The borders of the first are moved past the second.
            let edit = crate::cutscene::ops::SubtitleEdit {
                line: 0,
                start_ms: Some(1500),
                duration_ms: Some(400),
            };
            let head = ws.head();
            retime(&game, &mut ws, movie, &edit).unwrap();
            assert_eq!(ws.head(), head + 1, "one operation");
            let lines = read(&game, &ws, &index, movie).unwrap();
            let first: Vec<_> = (lines.iter())
                .map(|l| (l.start_ms, l.texts["en"].as_str()))
                .collect();
            assert_eq!(first, [(900, "Two"), (1500, "First"), (2000, "Three")]);
            assert_eq!(lines[1].duration_ms, 400);
            let none = crate::cutscene::ops::SubtitleEdit { line: 9, ..edit };
            assert!(retime(&game, &mut ws, movie, &none).is_err());
        }
        let (_, tob) = find(&game, &ws, "fmv01").unwrap().unwrap();
        assert_eq!(tob.groups.len(), 2, "the title stays");
        let unknown = vec![("xx".to_owned(), vec![line(0, "One")])];
        assert!(import(&game, &mut ws, &index, "attract", &unknown).is_err());
        while ws.head() > 0 {
            ws.undo().unwrap();
        }
        assert!(read(&game, &ws, &index, "attract").unwrap().is_empty());
    }
}
