//! Missions made from a description: goals, texts, reward, failure.
//!
//! A mission of the game is a handful of SimGroup objects that send each
//! other messages (docs/analysis/story.md §3 and §8). [`MissionSpec`] says
//! what the mission is; [`create`] turns it into those objects, the strings
//! of every language and the saved variable, as one undoable operation;
//! [`check`](check::check) looks a finished mission over.
//!
//! ```text
//! start ─> [Checkpoint] ─> ready ─> goal 1 ─> goal 2 … ─> reached
//!              ^                      │                     └> variable, fanfare, reward,
//!              └──── failure <────────┘                        autosave, what comes next
//! ```
//!
//! With one place to reach, no failure and [`Repeat::Always`] the objects are
//! those of the first example of the toolkit (`examples/quests/new-quest.sh`
//! before it called this module), object for object; the differences are
//! listed in the test that compares the two.
//!
//! What was seen in the running game and what is only read in its code is
//! said by [`Goal::confidence`] and by the notes of the check.

pub mod build;
pub mod check;
pub mod rescue;
pub mod templates;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::game_types::message;
use crate::hash::string_id;
use crate::resource::simgroup::Guid;
use crate::text::{NewString, valid_name};
use crate::{Error, Result};

pub use build::{Created, Plan, Rehearsal, Trial, create, plan, rehearse};
pub use check::{Finding, Kind as FindingKind, Report, check, missions, texts};

/// Most goals of one mission: a `MultiManager` that takes them all off the
/// screen has eight outputs, two of them are used by the timer and the state.
pub const MAX_GOALS: usize = 6;

/// Size of the box around a place, metres (as in the first example).
pub const PLACE_SIZE: [f32; 3] = [6.0, 4.0, 6.0];

/// Weapons whose hand-out was seen in the running game
/// (docs/analysis/handing-out.md §2): GUID of the `Gun` and its name.
pub const WEAPONS: [(&str, &str); 2] = [
    ("d320c8321f543bee535a414b414c3230", "pistol"),
    ("4db4c75875125aba41545a3032373358", "tommy gun"),
];

/// Families whose name the game's `TestBuildingOwnership` objects use.
pub const PLAYER_FAMILY: &str = "corleone";

fn bad(text: impl Into<String>) -> Error {
    Error::InvalidArgument(text.into())
}

/// A text in the languages of the game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Text {
    /// The text for languages without a translation.
    pub text: String,
    /// Language code (`en`, `es`, …) → text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub translations: BTreeMap<String, String>,
}

impl Text {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            translations: BTreeMap::new(),
        }
    }

    fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// A place of the level: a box, by its centre and size in metres (Y is up).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub position: [f32; 3],
    #[serde(default = "place_size")]
    pub size: [f32; 3],
}

fn place_size() -> [f32; 3] {
    PLACE_SIZE
}

impl Place {
    pub fn at(position: [f32; 3]) -> Self {
        Self {
            position,
            size: PLACE_SIZE,
        }
    }
}

/// A message something else of the game sends, and who it comes from: the
/// outcome of a talk, the death of a character, the end of another mission.
/// The character and the dialogue are only named here (the check looks
/// whether they exist); they are made elsewhere.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Signal {
    pub message: String,
    /// GUID of the character (a `CommonNPC` object) the message comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npc: Option<String>,
    /// The dialogue it comes from: a stream `gf2/globalfolder/dlg/<hash>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
}

/// What starts the mission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum Start {
    /// So many seconds after the level loads.
    Load {
        #[serde(default = "start_delay")]
        delay: f32,
    },
    /// A message of the game, e.g. the `on_started` of a checkpoint.
    Signal(Signal),
    /// The player comes to a marked place.
    Place(Place),
}

fn start_delay() -> f32 {
    30.0
}

/// The number the mission has in the story.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckpointSpec {
    /// Number of the checkpoint: free, and between its neighbours in the
    /// story (105 to 108 are free between 104 and 109).
    pub number: i32,
    /// Number of the chapter.
    pub chapter: i32,
}

/// What the player has to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum GoalKind {
    /// Come to a marked place, on foot or in a car.
    Reach(Place),
    /// A venue belongs to a family: `corleone` when left out.
    Own {
        /// Number of the venue in the venue table.
        venue: i32,
        #[serde(default = "player_family")]
        family: String,
        /// Where to put the marker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker: Option<[f32; 3]>,
    },
    /// Keep a venue for an uninterrupted interval. A loss cancels the timer.
    Hold {
        venue: i32,
        #[serde(default = "player_family")]
        family: String,
        seconds: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker: Option<[f32; 3]>,
    },
    /// Something sends a message while the goal is on the screen.
    Signal {
        #[serde(flatten)]
        signal: Signal,
        /// Where to put the marker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker: Option<[f32; 3]>,
    },
}

fn player_family() -> String {
    PLAYER_FAMILY.to_owned()
}

/// A one-shot request for enemies when this goal opens, or when their
/// call is heard while the goal is active. Each point is a separate spawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Wave {
    /// GUID of a GenomeFilter loaded in this city.
    pub filter: String,
    /// Optional call, e.g. the success message of a guard phone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// Individual spawn positions on the ground, Y up.
    pub posts: Vec<[f32; 3]>,
}

pub const MAX_WAVES: usize = 4;
pub const MAX_POSTS: usize = 8;

/// A goal with the text shown on the screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Goal {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waves: Vec<Wave>,
    /// Message sent upon completing this goal, e.g. to open the cell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_complete: Option<String>,
    pub text: Text,
    #[serde(flatten)]
    pub kind: GoalKind,
}

impl Goal {
    /// Where the marker of the goal stands.
    pub fn marker(&self) -> Option<[f32; 3]> {
        match &self.kind {
            GoalKind::Reach(p) => Some(p.position),
            GoalKind::Own { marker, .. }
            | GoalKind::Hold { marker, .. }
            | GoalKind::Signal { marker, .. } => *marker,
        }
    }
}

/// What the player gets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Reward {
    /// Dollars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub money: Option<i32>,
    /// GUIDs of `Gun` objects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weapons: Vec<String>,
}

impl Reward {
    pub fn is_empty(&self) -> bool {
        self.money.is_none() && self.weapons.is_empty()
    }
}

/// When the mission fails. The death of the player needs nothing here: the
/// game starts the current checkpoint again itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Fail {
    /// The reason shown to the player.
    pub text: Text,
    /// Seconds for all goals together, with a timer on the screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit: Option<f32>,
    /// Messages that fail the mission while a goal is on the screen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<Signal>,
}

/// Whether the mission can be played again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Repeat {
    /// Once done, the saved variable of the mission keeps it from starting.
    #[default]
    Once,
    /// The start works every time.
    Always,
}

/// A forward edge between one-based objective numbers. An edge without
/// `when` replaces normal completion. An edge with `when` is a second way
/// out while the objective is active, bypassing its completion effects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub from: usize,
    pub to: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

/// Optional personal details. Both use a private string key. The game
/// resolves a biography and a portrait frame through the recruit's name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RescueProfile {
    pub name: crate::npc::Text,
    pub biography: crate::npc::Text,
}

/// A new recruit in a locked house or a bank with an open entrance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Rescue {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub house: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank: Option<templates::Bank>,
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<RescueProfile>,
}

/// A mission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MissionSpec {
    /// Short name, the start of every message, string and variable of the
    /// mission: letters, digits and `_`, e.g. `dq`.
    pub id: String,
    /// Name for the maker; the game keeps it in the checkpoint and does not
    /// show it.
    pub title: String,
    /// The root stream of the city: `gf2/queens`, `gf2/miami`, `gf2/cuba`.
    pub level: String,
    /// Makes the mission a part of the story: it becomes the current
    /// checkpoint, which saves keep and which a death or a failure starts
    /// again. Without it the mission leaves the story alone, and a loaded
    /// save starts it from the beginning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<CheckpointSpec>,
    /// Puts the objects into a new stream of this name, loaded with the
    /// level (the checkpoint itself stays in the level); into the level when
    /// left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    pub start: Start,
    /// One to six goals. Without routes they run one after another.
    pub goals: Vec<Goal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<Route>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rescue: Option<Rescue>,
    /// The large line on the screen when the mission is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<Text>,
    #[serde(default, skip_serializing_if = "Reward::is_empty")]
    pub reward: Reward,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail: Option<Fail>,
    #[serde(default)]
    pub repeat: Repeat,
    /// The message sent five seconds after the end, e.g. the `load` of the
    /// next checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Hash the saved variable has in saves, 8 hexadecimal digits; chosen
    /// from the name when left out. Give the old one when a mission is made
    /// again, so that saves keep knowing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variable: Option<String>,
}

/// Reads a GUID of 32 hexadecimal digits.
pub fn parse_guid(text: &str) -> Result<Guid> {
    crate::live::proto::parse_guid(text.trim())
        .map(Guid)
        .ok_or_else(|| {
            bad(format!(
                "`{text}` is not a GUID (32 hexadecimal digits, as `level objects` and the graph show it)"
            ))
        })
}

impl MissionSpec {
    /// Reads a description in JSON.
    pub fn from_json(text: &str) -> Result<Self> {
        serde_json::from_str(text).map_err(|e| bad(format!("the description of the mission: {e}")))
    }

    /// A description to start from: a place to reach in New York, or with
    /// `full` three goals, a reward and a failure.
    pub fn example(full: bool) -> Self {
        let text = |t: &str, es: &str| Text {
            text: t.into(),
            translations: BTreeMap::from([("es".to_owned(), es.to_owned())]),
        };
        let mut spec = Self {
            id: "dq".into(),
            title: "Doctor quest".into(),
            level: "gf2/queens".into(),
            checkpoint: Some(CheckpointSpec {
                number: 105,
                chapter: 4,
            }),
            stream: None,
            start: Start::Load {
                delay: start_delay(),
            },
            routes: Vec::new(),
            rescue: None,
            goals: vec![Goal {
                waves: Vec::new(),
                on_complete: None,
                text: text("Go to the marked place", "Ve al lugar marcado"),
                kind: GoalKind::Reach(Place::at([-500.0, 6.6, -248.0])),
            }],
            complete: Some(text("Mission complete", "Misión completada")),
            reward: Reward::default(),
            fail: None,
            repeat: Repeat::Once,
            next: None,
            variable: None,
        };
        if full {
            spec.goals.push(Goal {
                waves: Vec::new(),
                on_complete: None,
                text: text("Take over the business", "Hazte con el negocio"),
                kind: GoalKind::Own {
                    venue: 26,
                    family: player_family(),
                    marker: Some([-480.0, 6.6, -248.0]),
                },
            });
            spec.goals.push(Goal {
                waves: Vec::new(),
                on_complete: None,
                text: text("Wait for the call", "Espera la llamada"),
                kind: GoalKind::Signal {
                    signal: Signal {
                        message: "checkpoint_104_started".into(),
                        ..Signal::default()
                    },
                    marker: None,
                },
            });
            spec.reward = Reward {
                money: Some(5000),
                weapons: vec![WEAPONS[0].0.into()],
            };
            spec.fail = Some(Fail {
                text: text("You are too late", "Llegas demasiado tarde"),
                time_limit: Some(300.0),
                signals: Vec::new(),
            });
        }
        spec
    }

    /// A message of the mission.
    pub fn message(&self, what: &str) -> String {
        format!("{}_{what}", self.id)
    }

    /// Name of the variable that says the mission is done.
    pub fn done_variable(&self) -> String {
        self.message("done")
    }

    /// Name of the variable that says which goal is on the screen.
    pub fn state_variable(&self) -> String {
        self.message("state")
    }

    /// The strings of the mission, named after it.
    pub fn strings(&self) -> Vec<NewString> {
        let mut out = Vec::new();
        let mut add = |name: String, text: &Text| {
            out.push(NewString {
                name,
                text: text.text.trim().to_owned(),
                translations: text
                    .translations
                    .iter()
                    .filter(|(_, t)| !t.trim().is_empty())
                    .map(|(l, t)| (l.trim().to_owned(), t.trim().to_owned()))
                    .collect(),
            });
        };
        for (i, goal) in self.goals.iter().enumerate() {
            add(self.objective_string(i), &goal.text);
        }
        if let Some(text) = &self.complete {
            add(self.message("complete"), text);
        }
        if let Some(fail) = &self.fail {
            add(self.message("failed"), &fail.text);
        }
        out
    }

    fn objective_string(&self, goal: usize) -> String {
        match goal {
            0 => self.message("objective"),
            n => self.message(&format!("objective{}", n + 1)),
        }
    }

    /// Whether the mission is no more than the first example of the toolkit:
    /// one place, nothing that can fail, nothing to remember.
    fn is_plain(&self) -> bool {
        self.checkpoint.is_some()
            && self.repeat == Repeat::Always
            && self.fail.is_none()
            && self.goals.len() == 1
            && self.goals[0].waves.is_empty()
            && self.goals[0].on_complete.is_none()
            && matches!(self.goals[0].kind, GoalKind::Reach(_))
            && !matches!(self.start, Start::Place(_))
    }

    /// One-based target after normal completion, or victory at the last goal.
    pub fn successor(&self, from: usize) -> Option<usize> {
        (from < self.goals.len()).then(|| {
            self.routes
                .iter()
                .find(|r| r.from == from && r.when.is_none())
                .map_or(from + 1, |r| r.to)
        })
    }

    pub fn alternative(&self, from: usize) -> Option<&Route> {
        self.routes
            .iter()
            .find(|r| r.from == from && r.when.is_some())
    }

    fn check_routes(&self) -> Result<()> {
        let mut sources = std::collections::BTreeSet::new();
        for r in &self.routes {
            if r.from == 0 || r.to <= r.from || r.to > self.goals.len() {
                return Err(bad(format!(
                    "route {} → {} must go forward to an existing objective",
                    r.from, r.to
                )));
            }
            if !sources.insert((r.from, r.when.is_some())) {
                return Err(bad(format!(
                    "goal {} has two exits of the same kind",
                    r.from
                )));
            }
            if let Some(message) = &r.when {
                let name = string_id(message);
                let goal = &self.goals[r.from - 1];
                let conflict = matches!(&goal.kind, GoalKind::Signal {signal, ..} if string_id(&signal.message) == name)
                    || self
                        .fail
                        .iter()
                        .flat_map(|f| &f.signals)
                        .any(|s| string_id(&s.message) == name)
                    || goal
                        .on_complete
                        .as_ref()
                        .is_some_and(|m| string_id(m) == name);
                if !message_name(message) || conflict || self.successor(r.from) == Some(r.to) {
                    return Err(bad(format!(
                        "goal {} needs a distinct branch message and destination",
                        r.from
                    )));
                }
            }
        }
        let mut reachable = [false; MAX_GOALS + 1];
        reachable[1] = true;
        for n in 1..=self.goals.len() {
            if !reachable[n] {
                return Err(bad(format!("goal {n} is unreachable from the start")));
            }
            if let Some(next) = self.successor(n) {
                reachable[next] = true;
            }
            if let Some(route) = self.alternative(n) {
                reachable[route.to] = true;
            }
        }
        Ok(())
    }

    /// Checks what can be checked without the game.
    pub fn validate(&self) -> Result<()> {
        if !valid_name(&self.id) || self.id.len() > 24 {
            return Err(bad(format!(
                "`{}` is not a name for a mission: use up to 24 letters, digits and _, starting with a letter",
                self.id
            )));
        }
        if self.title.trim().is_empty() {
            return Err(bad("the mission needs a name"));
        }
        if self.level.trim().is_empty() {
            return Err(bad(
                "the mission needs a level, e.g. gf2/queens (New York), gf2/miami or gf2/cuba",
            ));
        }
        if self.goals.is_empty() || self.goals.len() > MAX_GOALS {
            return Err(bad(format!(
                "a mission has 1 to {MAX_GOALS} goals, not {}",
                self.goals.len()
            )));
        }
        self.check_routes()?;
        if let Some(rescue) = &self.rescue {
            if let Some(profile) = &rescue.profile {
                for (field, text, limit) in [
                    ("name", &profile.name, 64),
                    ("biography", &profile.biography, 512),
                ] {
                    if std::iter::once(&text.text)
                        .chain(text.translations.values())
                        .any(|s| {
                            s.trim().is_empty()
                                || s.chars().any(char::is_control)
                                || s.chars().count() > limit
                        })
                    {
                        return Err(bad(format!(
                            "invalid rescue {field}, use a single line of 1–{limit} characters"
                        )));
                    }
                }
            }
            if !rescue.base.starts_with("NPC_CRW_") || !valid_name(&rescue.base) {
                return Err(bad("select a crew template (NPC_CRW_…)"));
            }
            if self.id != self.id.to_ascii_lowercase()
                || !self.routes.is_empty()
                || self.checkpoint.is_some()
                || self.repeat != Repeat::Once
                || !matches!(self.start, Start::Place(_))
                || self.goals.len() != 3
                || self
                    .goals
                    .iter()
                    .any(|g| !matches!(g.kind, GoalKind::Reach(_)))
                || self.fail.as_ref().and_then(|f| f.time_limit).is_none()
            {
                return Err(bad(
                    "a rescue needs a lowercase id, one attempt, a place start, three consecutive places, a time limit and no checkpoint",
                ));
            }
            if let Some(bank) = &rescue.bank {
                if !rescue.house.is_empty() {
                    return Err(bad("a bank rescue cannot control a locked door"));
                }
                bank.check(self)?;
            } else if parse_guid(&rescue.house)? == Guid([0; 16]) {
                return Err(bad("select a locked building"));
            }
        }
        let place = |what: &str, p: &Place| -> Result<()> {
            if !p.position.iter().all(|v| v.is_finite()) {
                return Err(bad(format!("{what}: the position is not a number")));
            }
            if !p.size.iter().all(|v| v.is_finite() && *v > 0.0) {
                return Err(bad(format!("{what}: the size must be more than zero")));
            }
            Ok(())
        };
        match &self.start {
            Start::Load { delay } if !delay.is_finite() || *delay < 0.0 => {
                return Err(bad("the delay of the start must not be negative"));
            }
            Start::Load { .. } => {}
            Start::Signal(s) => check_signal("the start", s)?,
            Start::Place(p) => place("the place of the start", p)?,
        }
        for (i, goal) in self.goals.iter().enumerate() {
            let what = format!("goal {}", i + 1);
            if goal.text.is_blank() {
                return Err(bad(format!("{what} has no text")));
            }
            if goal.waves.len() > MAX_WAVES {
                return Err(bad(format!("{what}: at most {MAX_WAVES} waves")));
            }
            if goal
                .on_complete
                .as_deref()
                .is_some_and(|m| !message_name(m))
            {
                return Err(bad(format!(
                    "{what}: a completion message must be one word"
                )));
            }
            for wave in &goal.waves {
                if parse_guid(&wave.filter)? == Guid([0; 16]) {
                    return Err(bad(format!("{what}: missing genome filter")));
                }
                if wave.call.as_deref().is_some_and(|m| !message_name(m)) {
                    return Err(bad(format!("{what}: a call must be one message")));
                }
                if !(1..=MAX_POSTS).contains(&wave.posts.len()) {
                    return Err(bad(format!("{what}: a wave needs 1 to {MAX_POSTS} posts")));
                }
                for &at in &wave.posts {
                    place(&what, &Place::at(at))?;
                }
            }
            match &goal.kind {
                GoalKind::Reach(p) => place(&what, p)?,
                GoalKind::Own { family, .. } | GoalKind::Hold { family, .. }
                    if family.trim().is_empty() =>
                {
                    return Err(bad(format!("{what}: which family must own the venue?")));
                }
                GoalKind::Hold { seconds, .. }
                    if !seconds.is_finite() || !(1.0..=36000.0).contains(seconds) =>
                {
                    return Err(bad(format!("{what}: hold for 1 to 36000 seconds")));
                }
                GoalKind::Own { .. } | GoalKind::Hold { .. } => {}
                GoalKind::Signal { signal, .. } => check_signal(&what, signal)?,
            }
            if goal
                .marker()
                .is_some_and(|m| !m.iter().all(|v| v.is_finite()))
            {
                return Err(bad(format!("{what}: the marker is not at a number")));
            }
        }
        if self.complete.as_ref().is_some_and(Text::is_blank) {
            return Err(bad("the line shown at the end is empty: leave it out"));
        }
        if self.reward.money.is_some_and(|m| m <= 0) {
            return Err(bad("the money of the reward must be more than zero"));
        }
        for w in &self.reward.weapons {
            parse_guid(w)?;
        }
        if let Some(fail) = &self.fail {
            if fail.text.is_blank() {
                return Err(bad("the failure has no text"));
            }
            if fail.time_limit.is_some_and(|t| !t.is_finite() || t < 1.0) {
                return Err(bad("the time limit must be at least a second"));
            }
            if fail.time_limit.is_none() && fail.signals.is_empty() {
                return Err(bad(
                    "nothing fails the mission: give a time limit or a message, or leave the failure out",
                ));
            }
            for s in &fail.signals {
                check_signal("the failure", s)?;
            }
        }
        if let Some(cp) = &self.checkpoint
            && cp.number <= 0
        {
            return Err(bad("the number of the checkpoint must be more than zero"));
        }
        if self.next.as_deref().is_some_and(|m| !message_name(m)) {
            return Err(bad(
                "the message sent at the end is empty or has a space: leave it out if nothing follows",
            ));
        }
        if let Some(h) = &self.variable {
            parse_hash(h)?;
        }
        Ok(())
    }
}

fn parse_hash(text: &str) -> Result<u32> {
    let t = text.trim().trim_start_matches("0x");
    u32::from_str_radix(t, 16)
        .ok()
        .filter(|h| *h != 0)
        .ok_or_else(|| bad(format!("`{text}` is not a hash of 8 hexadecimal digits")))
}

fn message_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_graphic())
}

fn check_signal(what: &str, s: &Signal) -> Result<()> {
    if !message_name(&s.message) {
        return Err(bad(format!(
            "{what}: a message is a word without spaces, not `{}`",
            s.message
        )));
    }
    if let Some(npc) = &s.npc {
        parse_guid(npc)?;
    }
    Ok(())
}

/// An error when a new message of the mission is one of the game: the two
/// would be the same message.
fn check_new_message(name: &str) -> Result<()> {
    if let Some(other) = message::collision(name) {
        return Err(bad(format!(
            "the message `{name}` has the hash of the game message `{other}`: choose another short name for the mission"
        )));
    }
    let hash = string_id(name);
    if message::engine_name(hash).is_some() || message::MessageCatalog::gf2().get(hash).is_some() {
        return Err(bad(format!(
            "`{name}` is a message of the game: choose another short name for the mission"
        )));
    }
    Ok(())
}
