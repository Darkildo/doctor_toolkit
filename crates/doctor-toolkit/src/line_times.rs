//! A spoken line on one scale of time: its voice as a wave, the subtitles
//! of every language over it, and the time to answer.
//!
//! Three kinds of lines have their texts in three places:
//!
//! - a **speech file** (`d_mob3_xxx_0001806.exa`): one text per language in
//!   the header of the sound, without times. The game shows it with the
//!   recording, so the bar is as long as the sound and cannot be cut;
//! - the sound of a **cut-scene**: a table of lines with a start and a
//!   length (`tob`) in the header of the sound;
//! - a **movie**: the same table as a resource of its own.
//!
//! How fast a text may go is measured on the game: 99.9 % of its lines keep
//! under [`READ_SPEED`] letters a second when [`KEPT`] is added to the
//! length of the line (`docs/formats/dialogues.md` §5.1). Slower than the
//! game's own fastest lines is no fault here, though it may be hard to read.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::cutscene::ops::{self, SubtitleEdit};
use crate::cutscene::{Cutscene, Source as SceneSource};
use crate::dialogue::{self, Catalog, DialogueRef};
use crate::game::{GameInstance, ResourceIndex};
use crate::resource::audio::Sample;
use crate::resource::dlg::{CHOICE_SLOTS, Dialogue, KIND_CHOICE, KIND_LINE, LINE_EVENT};
use crate::resource::dlg::{LINE_SPEAKER, OPTION_TIMEOUT};
use crate::resource::lh2::StringTable;
use crate::resource::speech;
use crate::workspace::{FileKey, Workspace};
use crate::{Error, Result, movie_subtitles, text};

/// Letters a second a text may go at.
pub const READ_SPEED: f32 = 22.0;
/// The Dutch texts of the game are longer than those of the other languages
/// for the same voices: they go at up to this.
pub const READ_SPEED_NL: f32 = 28.0;
/// Seconds a reader has besides the length of the line.
pub const KEPT: f32 = 1.0;
/// A new recording this much longer than that of the game is told, seconds.
pub const LONGER: f64 = 0.5;

/// The column `ss` holds the names of strings, `ll` a copy of another
/// language or nothing.
fn is_language(column: &str) -> bool {
    !matches!(column, "ss" | "ll")
}

/// Letters a second a text of a language may go at.
pub fn read_speed(language: &str) -> f32 {
    if language.eq_ignore_ascii_case("nl") {
        READ_SPEED_NL
    } else {
        READ_SPEED
    }
}

/// The seconds a text of a language needs on the screen.
pub fn read_seconds(language: &str, text: &str) -> f32 {
    let letters = text.trim().chars().count() as f32;
    (letters / read_speed(language) - KEPT).max(0.0)
}

/// The longest of [`read_seconds`].
fn longest(texts: &BTreeMap<String, String>) -> f32 {
    texts
        .iter()
        .map(|(l, t)| read_seconds(l, t))
        .fold(0.0, f32::max)
}

/// Where the texts of a scale come from; what [`retime`] changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum Origin {
    /// A speech file: the texts have no times of their own.
    Speech { entry: String },
    /// The sound of a cut-scene.
    Scene { entry: String },
    /// A movie.
    Movie { movie: String },
    /// A choice of a dialogue: nothing is said, the player reads.
    Choice { dialogue: String, node: usize },
}

impl Origin {
    /// Whether its subtitles have borders that can be moved.
    pub fn has_borders(&self) -> bool {
        matches!(self, Self::Scene { .. } | Self::Movie { .. })
    }
}

/// A text on the scale.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bar {
    /// The number [`retime`] knows it by.
    pub line: usize,
    pub start_ms: u32,
    pub duration_ms: u32,
    /// By language, small letters.
    pub texts: BTreeMap<String, String>,
}

impl Bar {
    fn seconds(&self) -> f32 {
        self.duration_ms as f32 / 1000.0
    }

    fn end_ms(&self) -> u64 {
        u64::from(self.start_ms) + u64::from(self.duration_ms)
    }
}

/// Something that does not fit.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum Problem {
    /// A text goes faster than anybody reads.
    TooFast {
        bar: usize,
        language: String,
        has: f32,
        needs: f32,
    },
    /// A text is shown past the end of the sound.
    PastEnd { bar: usize, by: f32 },
    /// Two texts at once.
    Overlap { bar: usize, by: f32 },
    /// The time to answer is too short to read the answers.
    ShortAnswer {
        language: String,
        has: f32,
        needs: f32,
    },
    /// The recording is longer than the line it takes the place of.
    LongerThanGame { now: f64, was: f64 },
    /// The sound goes on after the cut-scene has ended.
    PastScene { by: f32 },
}

impl Problem {
    pub const NAMES: [&'static str; 6] = [
        "too_fast",
        "past_end",
        "overlap",
        "short_answer",
        "longer_than_game",
        "past_scene",
    ];

    /// The text it is about.
    pub fn bar(&self) -> Option<usize> {
        match self {
            Self::TooFast { bar, .. } | Self::PastEnd { bar, .. } | Self::Overlap { bar, .. } => {
                Some(*bar)
            }
            _ => None,
        }
    }

    /// The name of the kind and its arguments.
    pub fn parts(&self) -> (&'static str, Vec<(&'static str, String)>) {
        let s = |v: f32| format!("{v:.1}");
        match self {
            Self::TooFast {
                bar,
                language,
                has,
                needs,
            } => (
                "too_fast",
                vec![
                    ("bar", bar.to_string()),
                    ("language", language.clone()),
                    ("has", s(*has)),
                    ("needs", s(*needs)),
                ],
            ),
            Self::PastEnd { bar, by } => {
                ("past_end", vec![("bar", bar.to_string()), ("by", s(*by))])
            }
            Self::Overlap { bar, by } => (
                "overlap",
                vec![
                    ("bar", bar.to_string()),
                    ("next", (bar + 1).to_string()),
                    ("by", s(*by)),
                ],
            ),
            Self::ShortAnswer {
                language,
                has,
                needs,
            } => (
                "short_answer",
                vec![
                    ("language", language.clone()),
                    ("has", s(*has)),
                    ("needs", s(*needs)),
                ],
            ),
            Self::LongerThanGame { now, was } => (
                "longer_than_game",
                vec![("now", s(*now as f32)), ("was", s(*was as f32))],
            ),
            Self::PastScene { by } => ("past_scene", vec![("by", s(*by))]),
        }
    }

    pub fn text(&self) -> String {
        let (name, args) = self.parts();
        let mut t = match name {
            "too_fast" => {
                "text {bar} ({language}) is shown for {has} s and needs {needs} s to be read"
            }
            "past_end" => "text {bar} is shown {by} s past the end of the sound",
            "overlap" => "texts {bar} and {next} are shown together for {by} s",
            "short_answer" => {
                "the player has {has} s to answer, the answers ({language}) need {needs} s to be read"
            }
            "longer_than_game" => {
                "the recording lasts {now} s, the line of the game {was} s: gestures and what \
                 follows are timed to the shorter one"
            }
            _ => "the sound goes on for {by} s after the cut-scene",
        }
        .to_owned();
        for (k, v) in args {
            t = t.replace(&format!("{{{k}}}"), &v);
        }
        t
    }
}

/// A line on its scale.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Scale {
    pub title: String,
    #[serde(flatten)]
    pub origin: Origin,
    /// Length of the sound; none when nothing is said (or, of a movie, not
    /// read).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<f64>,
    pub bars: Vec<Bar>,
    /// Seconds the player has to answer; none without a limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<f32>,
    /// The subtitles can be moved ([`retime`]).
    pub borders: bool,
    pub problems: Vec<Problem>,
}

impl Scale {
    /// Seconds from the start to the last thing on it.
    pub fn length(&self) -> f64 {
        self.bars
            .iter()
            .map(|b| b.end_ms() as f64 / 1000.0)
            .chain(self.voice)
            .chain(self.answer.map(f64::from))
            .fold(0.0, f64::max)
    }

    fn judge(mut self) -> Self {
        let mut out = Vec::new();
        // The answers of a choice are on the screen together, until one is
        // given.
        let one_by_one = !matches!(self.origin, Origin::Choice { .. });
        for (i, b) in self.bars.iter().enumerate().filter(|_| one_by_one) {
            // The worst language is told, not eight of them.
            let worst = b
                .texts
                .iter()
                .map(|(l, t)| (l, read_seconds(l, t)))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((language, needs)) = worst
                && needs > b.seconds()
            {
                out.push(Problem::TooFast {
                    bar: i,
                    language: language.clone(),
                    has: b.seconds(),
                    needs,
                });
            }
            if let Some(v) = self.voice {
                let by = b.end_ms() as f64 / 1000.0 - v;
                if by > 0.05 {
                    out.push(Problem::PastEnd {
                        bar: i,
                        by: by as f32,
                    });
                }
            }
            if let Some(next) = self.bars.get(i + 1) {
                let by = b.end_ms() as f64 - f64::from(next.start_ms);
                if by > 50.0 && next.start_ms >= b.start_ms {
                    out.push(Problem::Overlap {
                        bar: i,
                        by: by as f32 / 1000.0,
                    });
                }
            }
        }
        if let Some(has) = self.answer {
            let mut by_language: BTreeMap<&String, f32> = BTreeMap::new();
            for (l, t) in self.bars.iter().flat_map(|b| &b.texts) {
                *by_language.entry(l).or_default() +=
                    t.trim().chars().count() as f32 / read_speed(l);
            }
            let worst = by_language.into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((language, needs)) = worst
                && needs > has
            {
                out.push(Problem::ShortAnswer {
                    language: language.clone(),
                    has,
                    needs,
                });
            }
        }
        out.extend(self.problems);
        self.problems = out;
        self
    }
}

/// The loudness of a sound in `points` equal parts, 0 to 1.
pub fn wave(snu: &[u8], points: usize) -> Result<Vec<f32>> {
    let sample = Sample::parse_snu(snu)?;
    let channels = usize::from(sample.header.channels).max(1);
    Ok(wave_of(&sample.decode()?, channels, points))
}

/// [`wave`] of decoded samples (channels one after another in each frame).
pub fn wave_of(pcm: &[i16], channels: usize, points: usize) -> Vec<f32> {
    let frames = pcm.len() / channels.max(1);
    let points = points.min(frames);
    (0..points)
        .map(|k| {
            let from = frames * k / points * channels;
            let to = frames * (k + 1) / points * channels;
            let peak = pcm[from..to]
                .iter()
                .map(|s| s.unsigned_abs())
                .max()
                .unwrap_or(0);
            f32::from(peak) / 32768.0
        })
        .collect()
}

/// The entry of a speech file named by its entry, its file or its line
/// (`d_mob3_xxx_0001806`).
pub fn speech_entry(game: &GameInstance, name: &str) -> Result<String> {
    let name = name.trim();
    let found = crate::sound::archive_sounds(game.root(), Some(name))?;
    let exact = found.iter().find(|s| s.name.eq_ignore_ascii_case(name));
    // The first voice of a line stands before its other languages.
    let main = || found.iter().min_by_key(|s| s.name.len());
    exact
        .or_else(main)
        .map(|s| s.name.clone())
        .ok_or_else(|| Error::InvalidArgument(format!("no sound `{name}` in the archives")))
}

/// The scale of a speech file.
pub fn of_speech(game: &GameInstance, ws: &Workspace, entry: &str) -> Result<Scale> {
    let key = FileKey::archive_entry(entry.trim());
    let data = ws.current_file(game, &key)?;
    let seconds = Sample::parse_snu(&data)?.duration();
    let texts = speech_texts(&data)?;
    let mut problems = Vec::new();
    if ws.file_change(&key).is_some()
        && let Ok(old) = crate::workspace::files::original_data(game.root(), &key)
        && let Ok(old) = Sample::parse_snu(&old)
        && seconds > old.duration() + LONGER
    {
        problems.push(Problem::LongerThanGame {
            now: seconds,
            was: old.duration(),
        });
    }
    let bars = match texts.is_empty() {
        true => Vec::new(),
        false => vec![Bar {
            line: 0,
            start_ms: 0,
            duration_ms: (seconds * 1000.0).round() as u32,
            texts,
        }],
    };
    Ok(Scale {
        title: key.name().rsplit('\\').next().unwrap_or(entry).to_owned(),
        origin: Origin::Speech {
            entry: key.name().to_owned(),
        },
        voice: Some(seconds),
        bars,
        answer: None,
        borders: false,
        problems,
    }
    .judge())
}

fn speech_texts(data: &[u8]) -> Result<BTreeMap<String, String>> {
    let Some(table) = speech::subtitles(data)? else {
        return Ok(BTreeMap::new());
    };
    Ok(table
        .languages
        .iter()
        .zip(&table.strings)
        .filter_map(|(l, column)| {
            let l = l.to_ascii_lowercase();
            // `ss` holds the name of the string, `ll` nothing.
            let text = column.first().filter(|t| !t.trim().is_empty())?;
            is_language(&l).then(|| (l, text.clone()))
        })
        .collect())
}

/// The string tables of every language of the game.
pub struct Languages(Vec<(String, StringTable)>);

impl Languages {
    pub fn load(game: &GameInstance, ws: &Workspace, index: &ResourceIndex) -> Result<Self> {
        text::language_tables(game, index)?
            .into_iter()
            .map(|t| {
                let table = StringTable::parse(&ws.current_data(game, t.stream, t.resource)?)?;
                Ok((t.language.unwrap_or_default().to_ascii_lowercase(), table))
            })
            .collect::<Result<_>>()
            .map(Self)
    }

    fn texts(&self, hash: u32) -> BTreeMap<String, String> {
        self.0
            .iter()
            .filter_map(|(l, t)| {
                let at = t.find(hash)?;
                let text = t.strings.first()?.get(at)?;
                (!text.trim().is_empty() && is_language(l)).then(|| (l.clone(), text.clone()))
            })
            .collect()
    }
}

/// The scales of a cut-scene: one for every sound with subtitles.
pub fn of_scene(
    game: &GameInstance,
    ws: &Workspace,
    stream: &str,
    shot: Option<&str>,
) -> Result<Vec<Scale>> {
    let (stream, shot) = ops::locate(game, stream, shot)?;
    let source = SceneSource::new(game, Some(ws));
    let scene = Cutscene::load(&source, stream, shot)?;
    let tables = crate::cutscene::string_tables(&source, stream);
    let length = scene.duration();
    Ok(scene
        .audio
        .iter()
        .filter(|a| !a.subtitles.is_empty())
        .map(|a| {
            let bars: Vec<Bar> = a
                .subtitles
                .iter()
                .enumerate()
                .filter(|(_, s)| s.group == "subtitles")
                .map(|(line, s)| Bar {
                    line,
                    start_ms: s.start_ms,
                    duration_ms: s.duration_ms,
                    texts: tables
                        .iter()
                        .flat_map(|t| {
                            let column = t.texts(s.string).unwrap_or_default();
                            t.languages
                                .iter()
                                .zip(column)
                                .map(|(l, t)| (l.to_ascii_lowercase(), t.to_owned()))
                                .collect::<Vec<_>>()
                        })
                        .filter(|(l, t)| !t.trim().is_empty() && is_language(l))
                        .collect(),
                })
                .collect();
            let seconds = f64::from(a.duration_ms) / 1000.0;
            let mut problems = Vec::new();
            if let Some(start) = a.placement.start
                && length > 0.0
            {
                let by = start + seconds as f32 - length;
                // The words, not the tail of the music: past the last text.
                let said = bars.iter().map(Bar::end_ms).max().unwrap_or(0) as f32 / 1000.0;
                if by > 0.5 && start + said > length + 0.5 {
                    problems.push(Problem::PastScene {
                        by: start + said - length,
                    });
                }
            }
            Scale {
                title: format!(
                    "{}: {}",
                    scene.name,
                    a.entry.rsplit('\\').next().unwrap_or(&a.entry)
                ),
                origin: Origin::Scene {
                    entry: a.entry.clone(),
                },
                voice: Some(seconds),
                bars,
                answer: None,
                borders: true,
                problems,
            }
            .judge()
        })
        .collect())
}

/// The scale of a movie; its sound is not read (`voice` is none).
pub fn of_movie(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    movie: &str,
) -> Result<Scale> {
    let name = movie_subtitles::movie_name(movie);
    let lines = movie_subtitles::read(game, ws, index, movie)?;
    if lines.is_empty() {
        return Err(Error::InvalidArgument(format!(
            "the movie `{name}` has no subtitles"
        )));
    }
    Ok(Scale {
        title: name.clone(),
        origin: Origin::Movie { movie: name },
        voice: None,
        bars: lines
            .into_iter()
            .enumerate()
            .map(|(line, l)| Bar {
                line,
                start_ms: l.start_ms,
                duration_ms: l.duration_ms,
                texts: l
                    .texts
                    .into_iter()
                    .map(|(l, t)| (l.to_ascii_lowercase(), t))
                    .filter(|(l, t)| !t.trim().is_empty() && is_language(l))
                    .collect(),
            })
            .collect(),
        answer: None,
        borders: true,
        problems: Vec::new(),
    }
    .judge())
}

/// The scales of a dialogue by node: what is said, with the recording it
/// most likely plays, and the choices with the time to answer.
pub fn of_dialogue(
    catalog: &Catalog,
    game: &GameInstance,
    ws: &Workspace,
    languages: &Languages,
    of: &DialogueRef,
    d: &Dialogue,
) -> Vec<(usize, Scale)> {
    let near = catalog.user_streams(of);
    let mut out = Vec::new();
    for (i, node) in d.nodes.iter().enumerate() {
        if node.kind == KIND_LINE {
            let event = node.word(LINE_EVENT).unwrap_or(0);
            let speaker = node.word(LINE_SPEAKER).unwrap_or(0);
            let entry = catalog
                .candidates(event, speaker, &near)
                .first()
                .and_then(|l| l.entries.first().cloned());
            if let Some(entry) = entry
                && let Ok(scale) = of_speech(game, ws, &entry)
            {
                out.push((i, scale));
            }
        } else if node.kind == KIND_CHOICE {
            let bars: Vec<Bar> = (0..CHOICE_SLOTS)
                .filter(|o| *o != OPTION_TIMEOUT)
                .filter_map(|o| d.option_label(i, o))
                .enumerate()
                .map(|(line, label)| Bar {
                    line,
                    start_ms: 0,
                    duration_ms: 0,
                    texts: languages.texts(crate::hash::string_id(label)),
                })
                .collect();
            let timed = dialogue::run::timed(d, i);
            let has = f32::from_bits(node.word(0).unwrap_or(0));
            let answer = (timed && has > 0.0).then_some(has);
            let bars = bars
                .into_iter()
                .map(|b| Bar {
                    // Without a limit: as long as it takes to read.
                    duration_ms: (answer.unwrap_or_else(|| longest(&b.texts).max(1.0)) * 1000.0)
                        as u32,
                    ..b
                })
                .collect();
            out.push((
                i,
                Scale {
                    title: format!("{} {i}", of.name.rsplit('/').next().unwrap_or_default()),
                    origin: Origin::Choice {
                        dialogue: of.name.clone(),
                        node: i,
                    },
                    voice: None,
                    bars,
                    answer,
                    borders: false,
                    problems: Vec::new(),
                }
                .judge(),
            ));
        }
    }
    out
}

/// Moves the borders of a text: one operation of the workspace. Returns its
/// label and what is worth knowing about it.
pub fn retime(
    game: &GameInstance,
    ws: &mut Workspace,
    origin: &Origin,
    edit: &SubtitleEdit,
) -> Result<(String, Option<String>)> {
    match origin {
        Origin::Scene { entry } => {
            let what = entry.rsplit('\\').next().unwrap_or(entry).to_owned();
            let done = ops::retime(game, ws, entry, &what, edit)?;
            Ok((done.label, done.warning.or(Some(done.note))))
        }
        Origin::Movie { movie } => Ok((movie_subtitles::retime(game, ws, movie, edit)?, None)),
        Origin::Speech { .. } => Err(Error::InvalidArgument(
            "the subtitle of a speech file has no times: the game shows it for as long as the \
             recording plays; make the recording longer, or the text shorter"
                .into(),
        )),
        Origin::Choice { .. } => Err(Error::InvalidArgument(
            "the time to answer is set in the dialogue: the seconds of the choice".into(),
        )),
    }
}

/// What the workspace made worse: the speech files and the sounds of
/// cut-scenes it changed, `(file, text)`.
pub fn findings(game: &GameInstance, ws: &Workspace) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for change in ws.file_changes() {
        let name = change.key.name();
        if !name.to_ascii_lowercase().ends_with(".snu") {
            continue;
        }
        let Ok(now) = of_speech(game, ws, name) else {
            continue;
        };
        // What was too fast in the game stays its own affair.
        let before = crate::workspace::files::original_data(game.root(), &change.key)
            .ok()
            .and_then(|d| {
                Some((
                    Sample::parse_snu(&d).ok()?.duration(),
                    speech_texts(&d).ok()?,
                ))
            });
        for p in &now.problems {
            if let (Problem::TooFast { needs, has, .. }, Some((seconds, texts))) = (p, &before) {
                let short = longest(texts) - *seconds as f32;
                if needs - has <= short + 0.05 {
                    continue;
                }
            }
            out.push((name.to_owned(), format!("{}: {}", now.title, p.text())));
        }
    }
    out
}

#[cfg(test)]
mod tests;
