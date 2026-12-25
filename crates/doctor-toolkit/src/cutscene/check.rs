//! A look over a cut-scene as it is now: clips and models of the actors,
//! cameras, the sound track against the shots, subtitles in every language.
//!
//! The rules come from the cut-scenes of the game: the check finds nothing
//! wrong in any of them (`tests/corpus/cutscene_create.rs`).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::world::city_of;
use super::{Cutscene, Source};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::{sdbm, string_id};
use crate::level::edit::GroupAt;
use crate::resource::anim::{AnimBank, TYPE_BNK};
use crate::resource::anim_image::BankImage;
use crate::resource::simgroup::{Object, SimGroup, Value};
use crate::resource::smb::TYPE_SMB;
use crate::resource::trinity::{Command, TYPE_TRINITY_SEQ_MASTER};
use crate::text;
use crate::workspace::{ResourceKey, Workspace};

/// A sound may end that much after the last shot without a word about it, s.
const TAIL: f32 = 0.5;
/// Frames per second of clips.
const CLIP_RATE: f32 = 30.0;

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// How it will look; often as wanted.
    Note,
    /// It plays, but probably not as wanted.
    Warning,
    /// The shot cannot play as it says.
    Error,
}

/// What was found.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Kind {
    /// The sequence links a shot its stream does not have.
    NoShot { id: String },
    /// The stream with the actors of the shot is not there.
    NoStream { stream: String },
    /// The shot makes an actor its stream has no object of.
    NoObject { actor: String },
    /// The object of the actor shows nothing: no model, or one that names no
    /// parts and no mesh.
    NoModel { actor: String },
    /// No bank of the shot has the clip.
    NoClip { actor: String, clip: String },
    /// The shot starts no clip for the actor.
    NoAnimation { actor: String },
    /// The clip ends before the shot and does not repeat.
    ClipShort {
        actor: String,
        clip: String,
        clip_seconds: f32,
        needed: f32,
    },
    /// The shot makes no camera.
    NoCamera,
    /// The camera has no path.
    CameraWithoutKeys,
    /// The cut-scene names a sound no bank has, or its file is missing.
    NoSound { sound: String },
    /// The sound goes on after the last shot.
    SoundLonger { sound: f32, shots: f32 },
    /// The shots go on after the sound.
    SoundShorter { sound: f32, shots: f32 },
    /// A subtitle after the last shot.
    SubtitleLate { line: usize, start: f32 },
    /// Lines the language has no text of.
    NoText { language: String, lines: Vec<usize> },
    /// Lines a language shows in another language.
    NotTranslated { language: String, lines: Vec<usize> },
    /// The first shot does not bring the picture back from black.
    NoOpening,
    /// It starts while the other cut-scene plays or ends.
    StartsWithAnother { stream: String, message: String },
    /// The workspace adds shots or clips to streams the game has: they are
    /// read from the game, so the check sees them after an apply.
    AfterApply,
    /// Nothing says when the cut-scene starts.
    NoStart,
    /// The end tells nobody.
    NoEnd,
    /// The end tells something, a skip does not.
    SkipSilent { ended: String },
}

impl Kind {
    pub fn severity(&self) -> Severity {
        match self {
            Self::NoShot { .. }
            | Self::NoStream { .. }
            | Self::NoObject { .. }
            | Self::NoModel { .. }
            | Self::NoClip { .. }
            | Self::NoCamera
            | Self::CameraWithoutKeys
            | Self::NoSound { .. }
            | Self::StartsWithAnother { .. }
            | Self::NoText { .. } => Severity::Error,
            Self::NoAnimation { .. }
            | Self::ClipShort { .. }
            | Self::SoundLonger { .. }
            | Self::SubtitleLate { .. }
            | Self::NoStart
            | Self::SkipSilent { .. } => Severity::Warning,
            Self::SoundShorter { .. }
            | Self::NotTranslated { .. }
            | Self::NoOpening
            | Self::AfterApply
            | Self::NoEnd => Severity::Note,
        }
    }

    /// The code and what fills the places of a translated text.
    pub fn parts(&self) -> (&'static str, Vec<(&'static str, String)>) {
        let one = |k, v: &str| vec![(k, v.to_owned())];
        let s = |v: f32| format!("{v:.1}");
        let lines = |l: &[usize]| {
            let l: Vec<String> = l.iter().map(|n| (n + 1).to_string()).collect();
            l.join(", ")
        };
        match self {
            Self::NoShot { id } => ("no-shot", one("id", id)),
            Self::NoStream { stream } => ("no-stream", one("stream", stream)),
            Self::NoObject { actor } => ("no-object", one("actor", actor)),
            Self::NoModel { actor } => ("no-model", one("actor", actor)),
            Self::NoClip { actor, clip } => (
                "no-clip",
                vec![("actor", actor.clone()), ("clip", clip.clone())],
            ),
            Self::NoAnimation { actor } => ("no-animation", one("actor", actor)),
            Self::ClipShort {
                actor,
                clip,
                clip_seconds,
                needed,
            } => (
                "clip-short",
                vec![
                    ("actor", actor.clone()),
                    ("clip", clip.clone()),
                    ("seconds", s(*clip_seconds)),
                    ("needed", s(*needed)),
                ],
            ),
            Self::NoCamera => ("no-camera", vec![]),
            Self::CameraWithoutKeys => ("camera-without-keys", vec![]),
            Self::NoSound { sound } => ("no-sound", one("sound", sound)),
            Self::SoundLonger { sound, shots } => (
                "sound-longer",
                vec![("sound", s(*sound)), ("shots", s(*shots))],
            ),
            Self::SoundShorter { sound, shots } => (
                "sound-shorter",
                vec![("sound", s(*sound)), ("shots", s(*shots))],
            ),
            Self::SubtitleLate { line, start } => (
                "subtitle-late",
                vec![("line", (line + 1).to_string()), ("start", s(*start))],
            ),
            Self::NoText { language, lines: l } => (
                "no-text",
                vec![("language", language.clone()), ("lines", lines(l))],
            ),
            Self::NotTranslated { language, lines: l } => (
                "not-translated",
                vec![("language", language.clone()), ("lines", lines(l))],
            ),
            Self::NoOpening => ("no-opening", vec![]),
            Self::StartsWithAnother { stream, message } => (
                "starts-with-another",
                vec![("stream", stream.clone()), ("message", message.clone())],
            ),
            Self::AfterApply => ("after-apply", vec![]),
            Self::NoStart => ("no-start", vec![]),
            Self::NoEnd => ("no-end", vec![]),
            Self::SkipSilent { ended } => ("skip-silent", one("message", ended)),
        }
    }

    /// The finding in words.
    pub fn text(&self) -> String {
        let lines = |l: &[usize]| {
            let l: Vec<String> = l.iter().map(|n| (n + 1).to_string()).collect();
            l.join(", ")
        };
        match self {
            Self::NoShot { id } => {
                format!("the cut-scene plays shot {id}, which its stream does not have")
            }
            Self::NoStream { stream } => {
                format!("there is no stream {stream}: the shot has no actors and no clips")
            }
            Self::NoObject { actor } => {
                format!("the shot makes actor {actor}, but its stream has no such object")
            }
            Self::NoModel { actor } => format!("actor {actor} has no model: nothing is seen"),
            Self::NoClip { actor, clip } => {
                format!("actor {actor} plays the clip {clip}, which no bank of the shot has")
            }
            Self::NoAnimation { actor } => {
                format!("actor {actor} plays no clip in this shot: give one")
            }
            Self::ClipShort {
                actor,
                clip,
                clip_seconds,
                needed,
            } => format!(
                "the clip {clip} of {actor} lasts {clip_seconds:.1} s of the {needed:.1} s he is \
                 seen, and does not repeat"
            ),
            Self::NoCamera => "the shot has no camera".into(),
            Self::CameraWithoutKeys => {
                "the camera of the shot has no keys: it stands nowhere".into()
            }
            Self::NoSound { sound } => {
                format!("the sound track {sound} is not in the game nor in the workspace")
            }
            Self::SoundLonger { sound, shots } => format!(
                "the sound lasts {sound:.1} s, the shots {shots:.1} s: the end is not heard"
            ),
            Self::SoundShorter { sound, shots } => {
                format!("the sound lasts {sound:.1} s, the shots {shots:.1} s: the rest is silent")
            }
            Self::SubtitleLate { line, start } => format!(
                "subtitle {} comes at {start:.1} s, after the last shot: it is not shown",
                line + 1
            ),
            Self::NoText { language, lines: l } => {
                format!(
                    "no text in the language {language} for subtitle {}",
                    lines(l)
                )
            }
            Self::NotTranslated { language, lines: l } => format!(
                "the language {language} shows subtitle {} in another language",
                lines(l)
            ),
            Self::NoOpening => "the first shot has no fade in at its start: the game may leave \
                                the picture black when the cut-scene plays a second time"
                .into(),
            Self::StartsWithAnother { stream, message } => format!(
                "{message} starts it, and {stream} starts with it or sends it at its end: the \
                 game crashes when a cut-scene starts before another is put away; give the start \
                 a delay"
            ),
            Self::AfterApply => "shots or clips added to streams of the game are looked over \
                 after an apply"
                .into(),
            Self::NoStart => "no message starts the cut-scene (attribute 0)".into(),
            Self::NoEnd => "the cut-scene tells nobody that it is over (attribute 1)".into(),
            Self::SkipSilent { ended } => format!(
                "the end sends {ended}, a skip sends nothing: what waits for the end would wait \
                 forever (attribute 6)"
            ),
        }
    }
}

/// A finding and the shot it is about.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub severity: Severity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shot: Option<String>,
    #[serde(flatten)]
    pub kind: Kind,
    pub text: String,
}

impl Finding {
    fn new(shot: Option<&str>, kind: Kind) -> Self {
        Self {
            severity: kind.severity(),
            shot: shot.map(str::to_owned),
            text: kind.text(),
            kind,
        }
    }
}

/// The streams of the cut-scenes the workspace makes or changes: those with
/// a sequence object where the stream or the stream of a shot has a change.
pub fn changed(game: &GameInstance, ws: &Workspace) -> Result<Vec<String>> {
    let mut candidates = BTreeSet::new();
    for change in ws.changes() {
        let stream = change.key.stream.as_str();
        candidates.insert(stream.to_owned());
        if let Some((folder, _)) = stream.rsplit_once('/') {
            candidates.insert(folder.to_owned());
        }
    }
    let source = Source::new(game, Some(ws));
    let mut out = Vec::new();
    for name in candidates {
        let Some(stream) = game.find_stream(&name) else {
            continue;
        };
        let file = game.open_stream(stream)?;
        let shots =
            (file.layout().resources.iter()).any(|r| r.header.type_id == TYPE_TRINITY_SEQ_MASTER);
        if shots && !super::sequences_in(&source, stream)?.is_empty() {
            out.push(name);
        }
    }
    Ok(out)
}

/// The languages of the game in the order of its list: the columns of the
/// texts of a cut-scene. Empty for a game without the list.
pub fn languages(game: &GameInstance, index: &ResourceIndex) -> Vec<String> {
    text::language_tables(game, index)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| t.language)
        .collect()
}

/// Checks a cut-scene, the worst findings first. `languages` are those of
/// [`languages`].
pub fn check(
    source: &Source<'_>,
    languages: &[String],
    cutscene: &Cutscene,
) -> Result<Vec<Finding>> {
    let mut found = Vec::new();
    check_shots(source, cutscene, &mut found)?;
    check_sequence(cutscene, &mut found);
    check_others(source, cutscene, &mut found)?;
    check_sound(cutscene, &mut found);
    check_texts(source, languages, cutscene, &mut found)?;
    wait_for_apply(source, cutscene, &mut found)?;
    found.sort_by_key(|f: &Finding| std::cmp::Reverse(f.severity));
    Ok(found)
}

/// Takes back what is missing only until an apply: a shot, a clip or a bank of
/// sounds the workspace adds to a stream of the game.
fn wait_for_apply(
    source: &Source<'_>,
    cutscene: &Cutscene,
    found: &mut Vec<Finding>,
) -> Result<()> {
    let Some(ws) = source.workspace else {
        return Ok(());
    };
    let added = |stream: &str, type_id: u32| -> Result<Vec<ResourceKey>> {
        // A stream the workspace makes is staged whole: nothing waits in it.
        if ws.new_stream(stream).is_some() {
            return Ok(Vec::new());
        }
        let entries = super::store::entries(source.game, ws, stream)?.into_iter();
        Ok(entries
            .filter(|e| matches!(e.at, GroupAt::Added(_)) && e.key.type_id == type_id)
            .map(|e| e.key)
            .collect())
    };
    let shots: BTreeSet<String> = added(&cutscene.stream_name, TYPE_TRINITY_SEQ_MASTER)?
        .iter()
        .flat_map(|k| k.ids)
        .map(|id| format!("{id:08x}"))
        .collect();
    let mut clips: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    let lost = |f: &Finding| matches!(f.kind, Kind::NoClip { .. });
    for shot in &cutscene.shots {
        let name = shot.seq.source_name();
        if shot.stream.is_none()
            || !(found.iter()).any(|f| lost(f) && f.shot.as_deref() == Some(name))
        {
            continue;
        }
        let hashes = clips.entry(name.to_owned()).or_default();
        for key in added(&shot.stream_name, TYPE_BNK)? {
            if let Some(data) = ws.data(&key)? {
                hashes.extend(AnimBank::parse(&data)?.clips.iter().map(|c| c.hash));
            }
        }
    }
    let bank = !added(&cutscene.stream_name, TYPE_SMB)?.is_empty();
    let before = found.len();
    found.retain(|f| match &f.kind {
        Kind::NoShot { id } => !shots.contains(id),
        Kind::NoClip { clip, .. } => !(f.shot.as_ref())
            .and_then(|s| clips.get(s))
            .is_some_and(|c| c.contains(&sdbm(clip.to_ascii_lowercase().as_bytes()))),
        Kind::NoSound { .. } => !bank,
        _ => true,
    });
    if found.len() < before || bank {
        // The length without the new shots says nothing about the sound.
        found.retain(|f| {
            !matches!(
                f.kind,
                Kind::SoundLonger { .. } | Kind::SoundShorter { .. } | Kind::SubtitleLate { .. }
            )
        });
        found.push(Finding::new(None, Kind::AfterApply));
    }
    Ok(())
}

/// The other cut-scenes of the workspace: none may start this one while it
/// plays or ends (`docs/analysis/game-bench.md` §79).
fn check_others(source: &Source<'_>, cutscene: &Cutscene, found: &mut Vec<Finding>) -> Result<()> {
    let (Some(ws), Some(seq)) = (source.workspace, &cutscene.sequence) else {
        return Ok(());
    };
    let Some(start) = seq.start_message.clone().filter(|m| !m.is_empty()) else {
        return Ok(());
    };
    let mut starts = vec![start.clone()];
    if let Some(stream) = source.game.find_stream(&cutscene.stream_name) {
        starts.extend(relays(source, stream, seq.group, &start)?);
    }
    for name in changed(source.game, ws)? {
        let Some(stream) = source.game.find_stream(&name) else {
            continue;
        };
        if !loaded_together(&cutscene.stream_name, &name) {
            continue;
        }
        let others = super::sequences_in(source, stream)?;
        let with = others.iter().filter(|o| o.guid != seq.guid).find_map(|o| {
            [&o.start_message, &o.end_message, &o.next_message]
                .into_iter()
                .flatten()
                .find(|m| starts.iter().any(|s| m.eq_ignore_ascii_case(s)))
                .cloned()
        });
        if let Some(message) = with {
            let stream = name;
            found.push(Finding::new(
                None,
                Kind::StartsWithAnother { stream, message },
            ));
        }
    }
    Ok(())
}

/// Whether two streams can be in the world at once: those of two cities are
/// not, and the game itself uses one message in both (`play_trinity_sequence`
/// in Miami and in New York).
pub(super) fn loaded_together(a: &str, b: &str) -> bool {
    match (city_of(a), city_of(b)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// The messages the `MultiManager` objects of a SimGroup pass on as `play`
/// at once: the starts of a cut-scene that plays only the first time.
fn relays(source: &Source<'_>, stream: usize, group: usize, play: &str) -> Result<Vec<String>> {
    let file = source.game.open_stream(stream)?;
    let group = SimGroup::parse(&source.resource(stream, &file, group)?)?;
    let class = string_id("MultiManager");
    let text = |o: &Object, i: u16| match group.attr(o, class, i) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    Ok((group.objects.iter())
        .filter(|o| o.class == class)
        .filter(|o| text(o, 3).is_some_and(|m| m.eq_ignore_ascii_case(play)))
        .filter(|o| !matches!(group.attr(o, class, 4), Some(Value::Float(d)) if *d > 0.0))
        .filter_map(|o| text(o, 0))
        .collect())
}

fn check_sequence(cutscene: &Cutscene, found: &mut Vec<Finding>) {
    let Some(seq) = &cutscene.sequence else {
        return;
    };
    for id in &seq.shots {
        if !cutscene.shots.iter().any(|s| s.id == *id) {
            found.push(Finding::new(
                None,
                Kind::NoShot {
                    id: format!("{id:08x}"),
                },
            ));
        }
    }
    if let Some(first) = cutscene.shots.first()
        && !super::pieces::opens(first.block())
    {
        let name = first.seq.source_name();
        found.push(Finding::new(Some(name), Kind::NoOpening));
    }
    let empty = |m: &Option<String>| m.as_deref().is_none_or(|m| m.trim().is_empty());
    if empty(&seq.start_message) {
        found.push(Finding::new(None, Kind::NoStart));
    }
    if empty(&seq.end_message) {
        found.push(Finding::new(None, Kind::NoEnd));
    } else if seq.can_skip && empty(&seq.next_message) {
        let ended = seq.end_message.clone().unwrap_or_default();
        found.push(Finding::new(None, Kind::SkipSilent { ended }));
    }
}

fn check_shots(source: &Source<'_>, cutscene: &Cutscene, found: &mut Vec<Finding>) -> Result<()> {
    for shot in &cutscene.shots {
        let name = shot.seq.source_name();
        let mut say = |kind| found.push(Finding::new(Some(name), kind));
        let Some(stream) = shot.stream else {
            say(Kind::NoStream {
                stream: shot.stream_name.clone(),
            });
            continue;
        };
        let block = shot.block();
        let times = block.times();
        let file = source.game.open_stream(stream)?;
        let mut banks: BTreeMap<usize, BankImage> = BTreeMap::new();
        for clip in &shot.clips {
            if let std::collections::btree_map::Entry::Vacant(e) = banks.entry(clip.bank)
                && let Ok(bank) = BankImage::parse(&source.resource(stream, &file, clip.bank)?)
            {
                e.insert(bank);
            }
        }
        for actor in &shot.actors {
            if actor.class.is_none() {
                say(Kind::NoObject {
                    actor: actor.name.clone(),
                });
                continue;
            }
            if actor.metamodel.is_none() {
                say(Kind::NoModel {
                    actor: actor.name.clone(),
                });
            }
            let mut plays = false;
            for (command, time) in block.commands.iter().zip(&times) {
                let Command::ActorAnim {
                    actor: who,
                    clip,
                    speed,
                    ..
                } = command
                else {
                    continue;
                };
                if *who != actor.guid {
                    continue;
                }
                plays = true;
                let Some(info) = shot.clip(&clip.text) else {
                    say(Kind::NoClip {
                        actor: actor.name.clone(),
                        clip: clip.text.clone(),
                    });
                    continue;
                };
                let looping = banks
                    .get(&info.bank)
                    .and_then(|b| b.clips.get(info.clip))
                    .is_some_and(|c| c.looping());
                let lasts = info.frames as f32 / CLIP_RATE / speed.max(1e-3);
                let needed = shot.duration() - time;
                if !looping && lasts + TAIL < needed {
                    say(Kind::ClipShort {
                        actor: actor.name.clone(),
                        clip: clip.text.clone(),
                        clip_seconds: lasts,
                        needed,
                    });
                }
            }
            if !plays {
                say(Kind::NoAnimation {
                    actor: actor.name.clone(),
                });
            }
        }
        let made = |c: &Command| matches!(c, Command::CameraCreate { .. });
        let keyed = |c: &Command| {
            matches!(c, Command::CameraCurves { curves, .. }
                if curves.iter().any(|k| !k.is_empty()))
        };
        if !block.commands.iter().any(made) {
            say(Kind::NoCamera);
        } else if !block.commands.iter().any(keyed) {
            say(Kind::CameraWithoutKeys);
        }
    }
    Ok(())
}

fn check_sound(cutscene: &Cutscene, found: &mut Vec<Finding>) {
    let shots = cutscene.duration();
    if let Some(id) = cutscene.sequence.as_ref().and_then(|s| s.sound)
        && cutscene.audio.is_empty()
    {
        found.push(Finding::new(
            None,
            Kind::NoSound {
                sound: format!("{id:08x}"),
            },
        ));
    }
    // A track a sound cue plays is an effect beside the scene's own track.
    let own = cutscene
        .audio
        .iter()
        .filter(|t| t.placement.message.is_none());
    for track in own {
        let sound = track.duration_ms as f32 / 1000.0;
        if sound > shots + TAIL {
            found.push(Finding::new(None, Kind::SoundLonger { sound, shots }));
        } else if sound + TAIL < shots {
            found.push(Finding::new(None, Kind::SoundShorter { sound, shots }));
        }
        for (line, s) in track.subtitles.iter().enumerate() {
            let start = s.start_ms as f32 / 1000.0;
            if start >= shots {
                found.push(Finding::new(None, Kind::SubtitleLate { line, start }));
            }
        }
    }
}

/// Every line in every language of the game: a cut-scene has its texts in a
/// table of its own with a column per language.
fn check_texts(
    source: &Source<'_>,
    languages: &[String],
    cutscene: &Cutscene,
    found: &mut Vec<Finding>,
) -> Result<()> {
    let strings: Vec<u32> = cutscene
        .audio
        .iter()
        .flat_map(|t| &t.subtitles)
        .map(|s| s.string)
        .collect();
    if strings.is_empty() {
        return Ok(());
    }
    let file = source.game.open_stream(cutscene.stream)?;
    let tables = super::strings_in(source, cutscene.stream, &file);
    let column = |c: usize| -> Vec<Option<&str>> {
        strings
            .iter()
            .map(|&s| {
                let t = tables.iter().find_map(|t| t.texts(s))?;
                t.get(c).copied().filter(|t| !t.trim().is_empty())
            })
            .collect()
    };
    let first = column(0);
    for (c, language) in languages.iter().enumerate() {
        // The columns of names and of the longest translations.
        if ["SS", "LL"]
            .iter()
            .any(|l| language.eq_ignore_ascii_case(l))
        {
            continue;
        }
        let texts = column(c);
        let lines = |f: &dyn Fn(usize) -> bool| (0..texts.len()).filter(|&l| f(l)).collect();
        let missing: Vec<usize> = lines(&|l| texts[l].is_none());
        let same: Vec<usize> = lines(&|l| {
            c > 0 && texts[l].is_some() && texts[l] == first[l]
                // A name or a sigh is the same everywhere.
                && texts[l].is_some_and(|t| t.split_whitespace().count() > 2)
        });
        let language = language.clone();
        if !missing.is_empty() {
            found.push(Finding::new(
                None,
                Kind::NoText {
                    language,
                    lines: missing,
                },
            ));
        } else if !same.is_empty() {
            found.push(Finding::new(
                None,
                Kind::NotTranslated {
                    language,
                    lines: same,
                },
            ));
        }
    }
    Ok(())
}
