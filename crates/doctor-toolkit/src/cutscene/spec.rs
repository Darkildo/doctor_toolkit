//! The description of a new cut-scene: what the wizard, `cutscene create`
//! and the MCP tool give to [`super::build::create`].
//!
//! Positions are metres of the level, or of the `origin` when there is one;
//! times are seconds from the start of the shot (of the sound for
//! subtitles). Angles are degrees.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::mission::Place;
use crate::resource::trinity::camera_matrix;
use crate::workspace::key::normalize_stream;
use crate::{Error, Result};

/// The character stands for whoever the player is dressed as.
pub const PLAYER_LOOK: &str = "player";
/// The bank of the moves people share, where a clip without a bank is
/// looked for.
pub const COMMON_BANK: &str = "gf2/globals_global:bnk:c0e2841d";
/// The clip of an actor who is given none.
pub const STANDING_CLIP: &str = "idle";
/// Longest id: the names of shots, clips and messages are made of it.
const MAX_ID: usize = 24;
/// Longest shot name.
const MAX_SHOT: usize = 31;
/// The game holds that many actors and cameras of a shot (`0x00843D00`).
pub const MAX_ACTORS: usize = 32;
/// Shots of one description: the names count them with two digits. No limit
/// was found in the code of the game.
const MAX_SHOTS: usize = 99;
/// The lens of a camera without one, mm; the game's shots use 35 to 70.
pub const DEFAULT_FOCAL: f32 = 50.0;

pub(super) fn bad(text: impl Into<String>) -> Error {
    Error::InvalidArgument(text.into())
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}
fn yes() -> bool {
    true
}
fn one() -> f32 {
    1.0
}
fn five() -> f32 {
    5.0
}

/// A new cut-scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CutsceneSpec {
    /// Small letters, digits and `_`, starting with a letter: the names of
    /// the streams, the shots and the messages are made of it.
    pub id: String,
    /// The stream it loads with, usually a city (`gf2/cuba`).
    pub level: String,
    /// The new stream of the cut-scene [default: `gf2/doctor/<id>`]; every
    /// shot gets a stream of its own under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(default)]
    pub start: Start,
    /// Plays only the first time after the level is loaded. A place and the
    /// load of the level start it once in any case.
    #[serde(default)]
    pub once: bool,
    /// Seconds between the message of the start and the cut-scene [default:
    /// 0]. Needed when the message is the end of another cut-scene: the game
    /// is still putting that one away and crashes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay: f32,
    /// The message sent when it has played to its end [default:
    /// `<id>_ended`]: a mission or a conversation goes on with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// The message sent instead when the player skips it [default: the one
    /// of the end].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// Whether it may be skipped. The PC game has no key for it: a mod with
    /// the module of `examples/skip-cutscene` gives one.
    #[serde(default = "yes")]
    pub can_skip: bool,
    /// Where the zero of all positions is; without it they are positions of
    /// the level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// The sound track with its subtitles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundSpec>,
    pub shots: Vec<ShotSpec>,
}

/// What starts a cut-scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Start {
    /// A message of the logic: of a mission (`<mission>_started`), of a
    /// conversation, of a trigger. Empty: `<id>_play`.
    Message(String),
    /// The player comes to a place.
    Place(Place),
    /// The level is loaded, after that many seconds.
    Load { delay: f32 },
}

impl Default for Start {
    fn default() -> Self {
        Self::Message(String::new())
    }
}

/// The anchor of a cut-scene in the level.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub position: [f32; 3],
    #[serde(default)]
    pub yaw: f32,
}

/// The sound track: one recording for the whole cut-scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SoundSpec {
    /// The recording (an absolute path): wav, mp3, ogg, flac. Without one
    /// the track is silence as long as the shots: the game shows subtitles
    /// only with a sound track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<SubtitleSpec>,
}

/// A line of the subtitles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SubtitleSpec {
    /// Seconds from the start of the cut-scene.
    pub start: f32,
    pub seconds: f32,
    /// The text for languages without a translation.
    pub text: String,
    /// Language code (`en`, `es`, …) → text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub translations: BTreeMap<String, String>,
}

/// One shot: a length, a camera, actors and commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ShotSpec {
    /// The end of its name [default: `s01`, `s02`, …]; the shot is
    /// `<id>_<name>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its length.
    #[serde(default = "five")]
    pub seconds: f32,
    /// The camera's keys; one key is a camera that stands still.
    pub camera: Vec<CameraKeySpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actors: Vec<ActorSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<CommandSpec>,
}

/// Where the camera is at some moment, and where it looks.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CameraKeySpec {
    #[serde(default)]
    pub time: f32,
    pub position: [f32; 3],
    /// The point it looks at (instead of `rotation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_at: Option<[f32; 3]>,
    /// Angles about x, y, z in degrees, as `cutscene show` prints them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 3]>,
    /// The lens, millimetres [default: that of the key before, else 50].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focal_length: Option<f32>,
}

/// An actor of a shot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ActorSpec {
    /// His name in the shot: small letters, digits and `_`.
    pub name: String,
    /// Who he looks like: `player`, or a character of the game or a new one
    /// by its designer name (`NPC_CRW_0006`) or the GUID of its template.
    pub character: String,
    /// Where he stands: the point between his feet.
    pub position: [f32; 3],
    /// Where he faces, degrees about the vertical.
    #[serde(default)]
    pub yaw: f32,
    /// More places he is at later in the shot; he goes there in a line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<PathKeySpec>,
    /// What he does [default: he stands].
    #[serde(default, skip_serializing_if = "ClipSpec::is_default")]
    pub clip: ClipSpec,
}

/// A later place of an actor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PathKeySpec {
    pub time: f32,
    pub position: [f32; 3],
    #[serde(default)]
    pub yaw: f32,
}

/// The animation of an actor: a clip of the game or an animation file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ClipSpec {
    /// A clip of the game, by name or hash [default: `idle`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// The bank it is in (`gf2/globals_global:bnk:c0e2841d`) [default: the
    /// first bank of `gf2/globals_global` that has it].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank: Option<String>,
    /// An animation file instead (an absolute path): glTF, FBX or USD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// The animation of the file, its name or number [default: the first].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<String>,
    /// Whether it repeats [default: as the clip of the game does; an
    /// animation file does not].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looping: Option<bool>,
    /// How fast it plays.
    #[serde(default = "one")]
    pub speed: f32,
}

impl Default for ClipSpec {
    fn default() -> Self {
        Self {
            clip: None,
            bank: None,
            file: None,
            animation: None,
            looping: None,
            speed: 1.0,
        }
    }
}

impl ClipSpec {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Something that happens in a shot at a time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    #[serde(default)]
    pub time: f32,
    #[serde(rename = "do")]
    pub what: Action,
}

/// What a command of a shot does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Sends a message of the logic.
    Message(String),
    /// The picture goes to a colour [default: black] within that many
    /// seconds.
    FadeOut {
        seconds: f32,
        #[serde(default = "black")]
        color: [f32; 4],
    },
    /// The picture comes back from a colour.
    FadeIn {
        seconds: f32,
        #[serde(default = "black")]
        color: [f32; 4],
    },
    /// The hour of the day, `21:30`. It stays after the cut-scene.
    Hour(String),
    /// How fast time goes, 1 is normal. Set it back before the end.
    TimeScale(f32),
    /// The ranges of the shadow maps, metres, as the game's shots set them.
    ShadowRanges([f32; 4]),
    /// The shadow ranges of the level again.
    RestoreShadows,
}

fn black() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

/// Whether `text` can be a part of names: small letters, digits, `_`,
/// starting with a letter.
pub(super) fn is_name(text: &str, max: usize) -> bool {
    text.len() <= max
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub(super) fn check_message(message: &str) -> Result<()> {
    if message.is_empty() || message.len() > 60 || !message.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad(format!(
            "`{message}` is not a message name: up to 60 Latin letters, digits and signs, \
             without spaces"
        )));
    }
    Ok(())
}

impl CutsceneSpec {
    /// Reads a description from JSON.
    pub fn from_json(text: &str) -> Result<Self> {
        serde_json::from_str(text)
            .map_err(|e| bad(format!("not a description of a cut-scene: {e}")))
    }

    /// A description to start from: one shot of one man, or with `full` a
    /// little of everything.
    pub fn example(full: bool) -> Self {
        let actor = |name: &str, character: &str, position, yaw| ActorSpec {
            name: name.into(),
            character: character.into(),
            position,
            yaw,
            path: Vec::new(),
            clip: ClipSpec::default(),
        };
        let mut out = Self {
            id: "doctor_scene".into(),
            level: "gf2/cuba".into(),
            stream: None,
            start: Start::default(),
            once: false,
            delay: 0.0,
            ended: None,
            skipped: None,
            can_skip: true,
            origin: None,
            sound: None,
            shots: vec![ShotSpec {
                name: None,
                seconds: 6.0,
                camera: vec![CameraKeySpec {
                    position: [282.0, 1.6, 374.0],
                    look_at: Some([280.0, 1.2, 370.0]),
                    ..CameraKeySpec::default()
                }],
                actors: vec![actor("man", "NPC_CRW_0006", [280.0, 0.0, 370.0], 30.0)],
                commands: Vec::new(),
            }],
        };
        if !full {
            return out;
        }
        out.start = Start::Place(Place::at([285.0, 0.0, 380.0]));
        out.sound = Some(SoundSpec {
            file: None,
            subtitles: vec![SubtitleSpec {
                start: 1.0,
                seconds: 3.0,
                text: "You came after all.".into(),
                translations: [("es".to_owned(), "Al final has venido.".to_owned())].into(),
            }],
        });
        let first = &mut out.shots[0];
        first.camera.push(CameraKeySpec {
            time: 6.0,
            position: [281.0, 1.6, 372.0],
            look_at: Some([280.0, 1.5, 370.0]),
            focal_length: Some(70.0),
            ..CameraKeySpec::default()
        });
        first.commands.push(CommandSpec {
            time: 0.0,
            what: Action::FadeIn {
                seconds: 1.0,
                color: black(),
            },
        });
        out.shots.push(ShotSpec {
            name: None,
            seconds: 4.0,
            camera: vec![CameraKeySpec {
                position: [279.0, 1.7, 368.0],
                look_at: Some([281.0, 1.4, 372.0]),
                focal_length: Some(35.0),
                ..CameraKeySpec::default()
            }],
            actors: vec![
                actor("man", "NPC_CRW_0006", [280.0, 0.0, 370.0], 30.0),
                actor("boss", PLAYER_LOOK, [281.0, 0.0, 372.0], 210.0),
            ],
            commands: vec![CommandSpec {
                time: 2.0,
                what: Action::Message("doctor_scene_met".into()),
            }],
        });
        out
    }

    /// Name of the new stream.
    pub fn stream_name(&self) -> String {
        match self.stream.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() => normalize_stream(s),
            _ => format!("gf2/doctor/{}", self.id),
        }
    }

    /// The message that plays it.
    pub fn play_message(&self) -> String {
        match &self.start {
            Start::Message(m) if !m.trim().is_empty() && !self.relayed() => m.trim().to_owned(),
            _ => format!("{}_play", self.id),
        }
    }

    /// The message of its end.
    pub fn ended_message(&self) -> String {
        given(&self.ended).unwrap_or_else(|| format!("{}_ended", self.id))
    }

    /// Whether an object between the message and the cut-scene counts or
    /// waits.
    pub(super) fn relayed(&self) -> bool {
        self.once || self.delay > 0.0
    }

    /// The message of its being skipped.
    pub fn skipped_message(&self) -> String {
        given(&self.skipped).unwrap_or_else(|| self.ended_message())
    }

    /// Seconds of all its shots.
    pub fn seconds(&self) -> f32 {
        self.shots.iter().map(|s| s.seconds).sum()
    }

    /// Full names of the shots, `<id>_s01`.
    pub fn shot_names(&self) -> Vec<String> {
        self.shots
            .iter()
            .enumerate()
            .map(|(n, s)| s.full_name(&self.id, n))
            .collect()
    }

    /// Whether the description can be made, without looking at the game.
    pub fn validate(&self) -> Result<()> {
        if !is_name(&self.id, MAX_ID) {
            return Err(bad(format!(
                "`{}` is not an id: small Latin letters, digits and _, starting with a letter, \
                 up to {MAX_ID}",
                self.id
            )));
        }
        if self.level.trim().is_empty() {
            return Err(bad("choose the level it loads with, e.g. gf2/cuba"));
        }
        for m in [
            self.play_message(),
            self.ended_message(),
            self.skipped_message(),
        ] {
            check_message(&m)?;
        }
        if let Start::Message(m) = &self.start
            && !m.trim().is_empty()
        {
            check_message(m.trim())?;
        }
        if [self.ended_message(), self.skipped_message()].contains(&self.play_message()) {
            return Err(bad(format!(
                "`{}` both starts the cut-scene and says that it is over: it would play for ever",
                self.play_message()
            )));
        }
        if let Start::Load { delay } = self.start
            && !(0.0..=3600.0).contains(&delay)
        {
            return Err(bad("the delay of the start is between 0 and 3600 seconds"));
        }
        if !(0.0..=3600.0).contains(&self.delay) {
            return Err(bad("the delay of the start is between 0 and 3600 seconds"));
        }
        if self.delay > 0.0 && !matches!(self.start, Start::Message(_)) {
            return Err(bad(
                "`delay` is of a start by a message; the load of the level has its own",
            ));
        }
        if let Some(o) = &self.origin
            && !o.position.iter().chain([&o.yaw]).all(|v| v.is_finite())
        {
            return Err(bad("the origin is not a place"));
        }
        if self.shots.is_empty() || self.shots.len() > MAX_SHOTS {
            return Err(bad(format!("a cut-scene has 1 to {MAX_SHOTS} shots")));
        }
        let names = self.shot_names();
        let mut seen = BTreeSet::new();
        for (shot, name) in self.shots.iter().zip(&names) {
            shot.validate(name)?;
            if !seen.insert(name) {
                return Err(bad(format!("two shots are named {name}")));
            }
        }
        if let Some(sound) = &self.sound {
            sound.validate()?;
        }
        Ok(())
    }
}

fn given(message: &Option<String>) -> Option<String> {
    message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
}

fn resolve(file: &mut Option<PathBuf>, dir: &Path) {
    if let Some(f) = file.as_mut().filter(|f| f.is_relative()) {
        *f = dir.join(&*f);
    }
}

impl CutsceneSpec {
    /// Relative names of files start at folder `dir`: that of the file the
    /// description was read from.
    pub fn resolve_files(&mut self, dir: &Path) {
        if let Some(sound) = &mut self.sound {
            sound.resolve_files(dir);
        }
        for shot in &mut self.shots {
            shot.resolve_files(dir);
        }
    }
}

impl ClipSpec {
    pub fn resolve_files(&mut self, dir: &Path) {
        resolve(&mut self.file, dir);
    }
}

impl SoundSpec {
    pub fn resolve_files(&mut self, dir: &Path) {
        resolve(&mut self.file, dir);
    }

    pub fn validate(&self) -> Result<()> {
        for (n, line) in self.subtitles.iter().enumerate() {
            if line.text.trim().is_empty() {
                return Err(bad(format!("subtitle {} has no text", n + 1)));
            }
            if !(line.start >= 0.0 && line.start < 3600.0)
                || !(line.seconds > 0.0 && line.seconds < 3600.0)
            {
                return Err(bad(format!(
                    "subtitle {}: it starts at 0 or later and lasts more than 0 seconds",
                    n + 1
                )));
            }
        }
        Ok(())
    }
}

impl ShotSpec {
    pub fn resolve_files(&mut self, dir: &Path) {
        for actor in &mut self.actors {
            actor.clip.resolve_files(dir);
        }
    }

    /// `<id>_<name>` of the shot at place `n`.
    pub fn full_name(&self, id: &str, n: usize) -> String {
        match self.name.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => format!("{id}_{name}"),
            _ => format!("{id}_s{:02}", n + 1),
        }
    }

    pub fn validate(&self, name: &str) -> Result<()> {
        if !is_name(name, MAX_SHOT) {
            return Err(bad(format!(
                "`{name}` is not a shot name: small Latin letters, digits and _, up to \
                 {MAX_SHOT} with the id"
            )));
        }
        let wrong = |what: String| Err(bad(format!("shot {name}: {what}")));
        if !(self.seconds >= 0.1 && self.seconds <= 600.0) {
            return wrong("its length is between 0.1 and 600 seconds".into());
        }
        if self.camera.is_empty() {
            return wrong("the camera has no key: give at least its place at 0 s".into());
        }
        let mut last = -1.0f32;
        for key in &self.camera {
            key.validate().or_else(|e| wrong(e.to_string()))?;
            if key.time <= last {
                return wrong("the keys of the camera go one after another in time".into());
            }
            last = key.time;
        }
        if self.actors.len() > MAX_ACTORS {
            return wrong(format!("the game holds {MAX_ACTORS} actors of a shot"));
        }
        let mut names = BTreeSet::new();
        for actor in &self.actors {
            actor.validate().or_else(|e| wrong(e.to_string()))?;
            if !names.insert(actor.name.as_str()) {
                return wrong(format!("two actors are named {}", actor.name));
            }
        }
        for command in &self.commands {
            command.validate().or_else(|e| wrong(e.to_string()))?;
        }
        Ok(())
    }
}

impl CameraKeySpec {
    pub fn validate(&self) -> Result<()> {
        let numbers = self
            .position
            .iter()
            .chain(self.look_at.iter().flatten())
            .chain(self.rotation.iter().flatten());
        if self.time.is_nan() || self.time < 0.0 || !numbers.into_iter().all(|v| v.is_finite()) {
            return Err(bad("a camera key has a time from 0 and a place"));
        }
        match (self.look_at, self.rotation) {
            (Some(_), Some(_)) => {
                return Err(bad("a camera key has `look_at` or `rotation`, not both"));
            }
            (Some(p), None) if p == self.position => {
                return Err(bad("the camera looks at the point it is in"));
            }
            _ => {}
        }
        if self
            .focal_length
            .is_some_and(|f| !(5.0..=500.0).contains(&f))
        {
            return Err(bad("the lens of the camera is 5 to 500 mm"));
        }
        Ok(())
    }

    /// Position and angles, the angles near those of the key before.
    pub fn values(&self, before: Option<[f32; 6]>) -> [f32; 6] {
        let near = before.map_or([0.0; 3], |b| [b[3], b[4], b[5]]);
        let angles = match (self.look_at, self.rotation) {
            (_, Some(r)) => r,
            (Some(p), None) => look_angles(self.position, p, near),
            (None, None) => near,
        };
        let [x, y, z] = self.position;
        [x, y, z, angles[0], angles[1], angles[2]]
    }
}

/// The angles of a camera at `from` that looks at `to`, upright; the turn is
/// chosen near `near` so that a path does not spin round.
pub fn look_angles(from: [f32; 3], to: [f32; 3], near: [f32; 3]) -> [f32; 3] {
    let d: [f32; 3] = std::array::from_fn(|i| to[i] - from[i]);
    let flat = d[0].hypot(d[2]);
    // The camera looks along its −Z.
    let pitch = d[1].atan2(flat).to_degrees();
    let yaw = if flat > 1e-6 {
        (-d[0]).atan2(-d[2]).to_degrees()
    } else {
        near[1]
    };
    // Rz·Ry·Rx: with no roll about its own axis the angles are (pitch, yaw, 0).
    let [x, y, z, ..] = [pitch, super::edit::unwrap_degrees(yaw, near[1]), 0.0];
    debug_assert!({
        let m = camera_matrix([0.0, 0.0, 0.0, x, y, z]);
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-9);
        (0..3).all(|i| (-m[8 + i] - d[i] / len).abs() < 1e-2) || flat <= 1e-6
    });
    [x, y, z]
}

impl ActorSpec {
    pub fn validate(&self) -> Result<()> {
        if !is_name(&self.name, 20) {
            return Err(bad(format!(
                "`{}` is not an actor name: small Latin letters, digits and _, up to 20",
                self.name
            )));
        }
        let wrong = |what: String| Err(bad(format!("actor {}: {what}", self.name)));
        if self.character.trim().is_empty() {
            return wrong("choose who he looks like".into());
        }
        if !self
            .position
            .iter()
            .chain([&self.yaw])
            .all(|v| v.is_finite())
        {
            return wrong("his place is not three numbers".into());
        }
        let mut last = 0.0f32;
        for key in &self.path {
            if key.time.is_nan()
                || key.time <= last
                || !key.position.iter().chain([&key.yaw]).all(|v| v.is_finite())
            {
                return wrong("the times of his path grow from 0".into());
            }
            last = key.time;
        }
        if self.clip.file.is_some() && self.clip.clip.is_some() {
            return wrong("give a clip of the game or an animation file, not both".into());
        }
        if !(self.clip.speed > 0.0 && self.clip.speed <= 10.0) {
            return wrong("the speed of his clip is above 0 and up to 10".into());
        }
        Ok(())
    }
}

impl CommandSpec {
    pub fn validate(&self) -> Result<()> {
        if !(self.time >= 0.0 && self.time.is_finite()) {
            return Err(bad("the time of a command starts at 0"));
        }
        match &self.what {
            Action::Message(m) => check_message(m.trim()),
            Action::FadeOut { seconds, .. } | Action::FadeIn { seconds, .. }
                if !(0.0..=60.0).contains(seconds) =>
            {
                Err(bad("a fade takes 0 to 60 seconds"))
            }
            Action::Hour(text) if super::world::TimeOfDay::parse(text).is_none() => Err(bad(
                format!("`{text}` is not an hour of the day, e.g. 21:30"),
            )),
            Action::TimeScale(s) if !(*s > 0.0 && *s <= 4.0) => {
                Err(bad("the time scale is above 0 and up to 4"))
            }
            Action::ShadowRanges(r) if !r.iter().all(|v| (0.0..=1000.0).contains(v)) => {
                Err(bad("the shadow ranges are 0 to 1000 m"))
            }
            _ => Ok(()),
        }
    }
}
