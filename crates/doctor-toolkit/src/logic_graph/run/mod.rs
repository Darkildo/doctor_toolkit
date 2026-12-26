//! Running the logic of a scope without the game (stage 38).
//!
//! Objects of the SimGroups are actors. A message goes through a bus like
//! the game's (`0x00408A00`): every object that listens to the name gets
//! it, synchronously and depth first — a reaction that sends at once is
//! handled before the next listener gets the first message. Delays and
//! timers go to a queue ordered by game time. Classes whose handler was
//! read in `godfather2.exe` have a model ([`Model`]); every other object is
//! a black box: the message reaches it, the reaction is not known, and the
//! user may give one ([`ManualReaction`]). `LuaAudioScript` objects run
//! their chunks on the Lua 5.0 VM with the mock of the game's API
//! ([`crate::script::sim`]). The run is deterministic: the same input gives
//! the same journal ([`Entry`]).
//!
//! See `docs/logic-graph.md` §9.

pub mod coverage;
mod difference;
pub use difference::{RunComparison, compare_runs};
pub mod journal;
mod model;
mod spec;
pub mod state;
pub mod versus;
pub mod why;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::game::{GameInstance, ResourceIndex};
use crate::hash::string_id;
use crate::level::Location;
use crate::resource::lua::TYPE_LUA;
use crate::resource::lua::vm::Value as LuaValue;
use crate::resource::simgroup::{Guid, Value};
use crate::script::sim::{Sim, SimEvent};
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result};

use super::scope::{self, LoadedGroup};
use super::{LogicSchema, PinKind, ScopeSpec};

pub use spec::RunSpec;

pub use coverage::{Coverage, Gap, Level};
pub use journal::{
    Comparison, Entry, GameMessage, Matched, Took, What, Who, compare, parse_game_journal,
};
pub use model::{Model, Msg, Out, POST_SPAWN, Switch, TimerState};

use model::{Action, Attrs, Context};

/// An object of the run.
#[derive(Debug, Clone, Serialize)]
pub struct Actor {
    #[serde(serialize_with = "ser_location")]
    pub location: Location,
    /// Index of the object in its SimGroup.
    pub object: usize,
    pub stream: String,
    pub guid: Guid,
    pub class: String,
    /// `CMD_SetName`, empty when none.
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    /// Hash of the text it shows (`UIHudObjective`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_id: Option<u32>,
    /// Messages it listens to and the pins they come in by.
    pub listens: Vec<(Msg, String)>,
    /// Messages it may send, by the pins of its class, with the pin names.
    pub sends: Vec<(Msg, String)>,
    pub model: Model,
    /// Why the model says less than the game does; empty — all of it that
    /// matters to the logic is played.
    pub gaps: Vec<Gap>,
    /// It is not of the scope but of the city around it: a checkpoint that
    /// starts, or is started by, the logic of the scope.
    pub outside: bool,
    /// Whether it is in the game now.
    pub here: Here,
    /// Its listener is switched off: no message reaches it (told by the
    /// running game, [`state`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deaf: bool,
    /// Reactions given by the user.
    pub manual: Vec<ManualSend>,
    /// Number of its subscription to the bus: the last to come is called
    /// first.
    #[serde(skip)]
    order: u64,
}

/// Whether an object is in the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Here {
    Yes,
    /// Its stream is not loaded.
    NotLoaded,
    /// Taken away: by `MultiRemoveTarget`.
    Removed,
}

fn ser_location<S: serde::Serializer>(l: &Location, s: S) -> std::result::Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let mut st = s.serialize_struct("Location", 2)?;
    st.serialize_field("stream", &l.stream)?;
    st.serialize_field("resource", &l.resource)?;
    st.end()
}

impl Actor {
    /// The name, or the class and the place.
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            let tail = self.stream.rsplit('/').next().unwrap_or(&self.stream);
            format!("{}@{tail}:{}", self.class, self.object)
        } else {
            self.name.clone()
        }
    }

    fn who(&self, index: usize) -> Who {
        Who {
            kind: "object".into(),
            label: self.label(),
            actor: Some(index),
            guid: Some(self.guid.to_string()),
            class: Some(self.class.clone()),
        }
    }
}

/// A reaction the user gives an object (black boxes above all): when it
/// gets `on` (any message when `None`), it sends `send`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ManualReaction {
    /// The object: GUID, name, `#<actor>` or `<stream>#<resource>:<object>`.
    pub object: String,
    #[serde(default)]
    pub on: Option<String>,
    pub send: Vec<ManualOut>,
}

/// A message of a [`ManualReaction`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ManualOut {
    pub message: String,
    #[serde(default)]
    pub delay: f64,
}

/// A manual reaction attached to an actor.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ManualSend {
    pub on: Option<Msg>,
    pub send: Vec<Out>,
}

/// An input of the run: what the game or the player does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "input", content = "value", rename_all = "snake_case")]
pub enum Input {
    /// The SimGroups are loaded: `LuaAudioScript` objects with flag 1 start
    /// their scripts, then the game sends [`POST_SPAWN`].
    Load,
    /// The game sends a message (`iMsgNewCheckpointLoaded`, …).
    Message(String),
    /// The player enters a trigger volume (object selector).
    Enter(String),
    /// The player leaves a trigger volume.
    Exit(String),
    /// A game variable takes a value.
    Variable(String, i32),
    /// The current checkpoint (for `TestCurrentCheckpoint`).
    Checkpoint(i32),
    /// The current checkpoint starts again, as after a failure.
    Restart,
    /// A building belongs to a family now (name, or hash).
    Owner(i32, String),
    /// A stream came into the game: its objects are made.
    Stream(String),
    /// A stream left the game with its objects.
    Unload(String),
    /// Everything was loaded before the run began: what objects do at load
    /// is done already.
    Loaded,
}

impl Input {
    /// Parses `load`, `send:MSG`, `enter:OBJ`, `exit:OBJ`, `var:NAME=N`,
    /// `checkpoint:N`, `restart`, `owner:BUILDING=FAMILY`, `stream:NAME`,
    /// `unload:NAME`, `loaded`.
    pub fn parse(text: &str) -> Result<Self> {
        let t = text.trim();
        let bad = || Error::InvalidArgument(format!("bad event {t:?}"));
        if t.eq_ignore_ascii_case("load") {
            return Ok(Self::Load);
        }
        if t.eq_ignore_ascii_case("restart") {
            return Ok(Self::Restart);
        }
        if t.eq_ignore_ascii_case("loaded") {
            return Ok(Self::Loaded);
        }
        let (k, v) = t.split_once(':').ok_or_else(bad)?;
        let v = v.trim();
        if v.is_empty() {
            return Err(bad());
        }
        Ok(match k.trim().to_ascii_lowercase().as_str() {
            "send" | "message" | "msg" => Self::Message(v.to_owned()),
            "enter" => Self::Enter(v.to_owned()),
            "exit" | "leave" => Self::Exit(v.to_owned()),
            "var" | "variable" => {
                let (n, x) = v.split_once('=').ok_or_else(bad)?;
                Self::Variable(n.trim().to_owned(), x.trim().parse().map_err(|_| bad())?)
            }
            "checkpoint" | "cp" => Self::Checkpoint(v.parse().map_err(|_| bad())?),
            "owner" => {
                let (n, f) = v.split_once('=').ok_or_else(bad)?;
                let f = f.trim();
                if f.is_empty() {
                    return Err(bad());
                }
                Self::Owner(n.trim().parse().map_err(|_| bad())?, f.to_owned())
            }
            "stream" => Self::Stream(v.to_owned()),
            "unload" => Self::Unload(v.to_owned()),
            _ => return Err(bad()),
        })
    }

    /// Text as [`Self::parse`] reads it.
    pub fn text(&self) -> String {
        match self {
            Self::Load => "load".into(),
            Self::Message(m) => format!("send:{m}"),
            Self::Enter(o) => format!("enter:{o}"),
            Self::Exit(o) => format!("exit:{o}"),
            Self::Variable(n, v) => format!("var:{n}={v}"),
            Self::Checkpoint(n) => format!("checkpoint:{n}"),
            Self::Restart => "restart".into(),
            Self::Owner(n, f) => format!("owner:{n}={f}"),
            Self::Stream(s) => format!("stream:{s}"),
            Self::Unload(s) => format!("unload:{s}"),
            Self::Loaded => "loaded".into(),
        }
    }
}

/// The hash of a family: its name, or the hash as 8 hexadecimal digits.
fn family_hash(text: &str) -> u32 {
    let t = text.trim();
    let hex = t.strip_prefix("0x").unwrap_or(t);
    match u32::from_str_radix(hex, 16) {
        Ok(h) if hex.len() == 8 => h,
        _ => string_id(t),
    }
}

/// Parses a list of inputs with times: `wait:S` moves the time on, `at:T:`
/// before an input puts it at time `T`; the others come at the current
/// time. Several may be in one text, separated by `;` or `,`.
pub fn parse_inputs(texts: &[String]) -> Result<Vec<(f64, Input)>> {
    let mut out = Vec::new();
    let mut now = 0.0f64;
    for part in texts
        .iter()
        .flat_map(|t| t.split([';', ',']))
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        let lower = part.to_ascii_lowercase();
        if let Some(s) = lower.strip_prefix("wait:") {
            let s: f64 = s
                .trim()
                .parse()
                .map_err(|_| Error::InvalidArgument(format!("bad wait {part:?}")))?;
            now += s.max(0.0);
            continue;
        }
        if lower.starts_with("at:") {
            let rest = &part[3..];
            let (t, input) = rest
                .split_once(':')
                .ok_or_else(|| Error::InvalidArgument(format!("bad event {part:?}")))?;
            let t: f64 = t
                .trim()
                .parse()
                .map_err(|_| Error::InvalidArgument(format!("bad time in {part:?}")))?;
            out.push((t.max(0.0), Input::parse(input)?));
            continue;
        }
        out.push((now, Input::parse(part)?));
    }
    Ok(out)
}

/// A point where [`Run::run`] stops.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "on", content = "value", rename_all = "snake_case")]
pub enum Breakpoint {
    /// Before the message is sent (by hash).
    Message(u32),
    /// Before the object gets any message.
    Object(usize),
}

/// How far [`Run::run`] goes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Until {
    /// This many steps.
    Steps(usize),
    /// Until a message has been sent.
    Message,
    /// Until game time `t` (seconds).
    Time(f64),
    /// Until nothing is left to do.
    Idle,
}

/// Why [`Run::run`] stopped.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "stop", content = "value", rename_all = "snake_case")]
pub enum Stop {
    Steps,
    Message,
    Time,
    /// Nothing left: no message to deliver, no timer.
    Idle,
    /// A breakpoint, before what it names.
    Breakpoint(String),
    /// The step limit.
    Limit,
}

/// What one step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    Did,
    Idle,
    Break,
}

/// Options of a run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunOptions {
    /// Seed of `rand()` for `TriggerRandom` (the game's own state is not
    /// known; 1 is `rand()`'s seed at start).
    pub seed: u32,
    /// Synchronous sends deeper than this are a loop without delay (the
    /// game would overflow its stack).
    pub max_depth: u32,
    /// Run `LuaAudioScript` chunks.
    pub lua: bool,
    /// A checkpoint finds its streams loaded in the next frame; else it
    /// waits for the message that says so.
    pub streams_at_once: bool,
    /// `TriggerRandom` picks by the seed; else what it picked is told from
    /// outside (a trace of the game).
    pub rolls: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            seed: 1,
            max_depth: 64,
            lua: true,
            streams_at_once: true,
            rolls: true,
        }
    }
}

/// What a run starts from.
#[derive(Default)]
pub struct RunInput {
    pub groups: Vec<LoadedGroup>,
    /// Data of `lua` resources by resource id.
    pub chunks: HashMap<u32, Vec<u8>>,
    /// Variables of the variable dictionaries: name, start value.
    pub variables: Vec<(String, i32)>,
    /// Entry hash of a dictionary → hash of the name of its variable. The
    /// objects of a SimGroup name a variable by the first, Lua by the second.
    pub entries: HashMap<u32, u32>,
    /// Checkpoints of the cities around the scope: SimGroups with the
    /// objects of them that take part.
    pub around: Vec<(LoadedGroup, Vec<usize>)>,
}

/// The checkpoints of the city streams around a scope that start its logic
/// or are started by it: all 166 of the game lie in the root streams, apart
/// from their missions (`docs/analysis/story.md` §3.1).
fn checkpoints_around(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    spec: &ScopeSpec,
    groups: &[LoadedGroup],
) -> Vec<(LoadedGroup, Vec<usize>)> {
    if !matches!(spec, ScopeSpec::Mission(_) | ScopeSpec::Checkpoint(_)) {
        return Vec::new();
    }
    let Ok(inside) = scope::streams(game, spec) else {
        return Vec::new();
    };
    let Ok(parents) = game.stream_parents() else {
        return Vec::new();
    };
    let inside: HashSet<usize> = inside.into_iter().collect();
    let around: Vec<usize> =
        crate::level::Scope::new(game, &parents, &inside.iter().copied().collect::<Vec<_>>())
            .streams
            .into_iter()
            .filter(|s| !inside.contains(s))
            .collect();
    let Ok(locations) = scope::groups(game, index, &ScopeSpec::Streams(around)) else {
        return Vec::new();
    };
    let schema = LogicSchema::gf2();
    let mut said: HashSet<u32> = HashSet::new();
    for g in groups {
        for o in &g.group.objects {
            for op in schema.object_pins(&g.group, o) {
                if matches!(op.attr.pin, PinKind::In | PinKind::Out)
                    && let Some(Value::String(s)) = &op.value
                    && !s.is_empty()
                {
                    said.insert(string_id(s));
                }
            }
        }
    }
    let (loaded, _) = scope::load(game, ws, &locations);
    let failure = string_id("CheckpointFailure");
    let mut out = Vec::new();
    for g in loaded {
        let mut take: Vec<usize> = Vec::new();
        let mut current: HashSet<Guid> = HashSet::new();
        for (i, o) in g.group.objects.iter().enumerate() {
            let a = Attrs {
                group: &g.group,
                object: o,
            };
            if o.class == model::class::CHECKPOINT
                && (7..=10).any(|k| {
                    a.msg(model::class::CHECKPOINT, k)
                        .is_some_and(|m| said.contains(&m.hash))
                })
            {
                take.push(i);
                current.insert(o.guid);
            }
        }
        for (i, o) in g.group.objects.iter().enumerate() {
            let a = Attrs {
                group: &g.group,
                object: o,
            };
            if o.class == failure
                && (a.guid(failure, 2).is_some_and(|c| current.contains(&c))
                    || a.msg(failure, 3).is_some_and(|m| said.contains(&m.hash)))
            {
                take.push(i);
            }
        }
        if !take.is_empty() {
            take.sort_unstable();
            out.push((g, take));
        }
    }
    out
}

/// Reads the SimGroups of a scope, the Lua chunks their `LuaAudioScript`
/// objects run and the game's variable dictionaries (the workspace's
/// version where it has one). Groups that fail to read are returned.
pub fn load(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    spec: &ScopeSpec,
) -> Result<(RunInput, Vec<(Location, Error)>)> {
    let locations = scope::groups(game, index, spec)?;
    let (groups, errors) = scope::load(game, ws, &locations);
    let mut wanted: HashSet<u32> = HashSet::new();
    for g in &groups {
        for o in &g.group.objects {
            if let Some(Value::Guid(id)) = g.group.attr(o, model::class::LUA_AUDIO_SCRIPT, 3)
                && let Some(id) = id.resource_id()
            {
                wanted.insert(id);
            }
        }
    }
    let mut chunks = HashMap::new();
    let dict_type = crate::resource::logic::TYPE_VARIABLE_DICTIONARY;
    let mut variables = Vec::new();
    let mut seen_vars = HashSet::new();
    let mut entries = HashMap::new();
    let read = |stream: usize,
                resource: usize,
                header: &crate::container::ustream::ResourceHeader|
     -> Option<Vec<u8>> {
        let file = &game.streams()[stream];
        let key = ResourceKey::new(&file.stream_name(), header);
        if let Some(d) = ws.and_then(|w| w.data(&key).ok().flatten()) {
            return Some(d);
        }
        game.open_stream(stream).ok()?.resource_data(resource).ok()
    };
    for e in &index.entries {
        if e.header.type_id == TYPE_LUA && wanted.contains(&e.header.ids[3]) {
            if let Some(d) = read(e.stream as usize, e.resource as usize, &e.header) {
                chunks.entry(e.header.ids[3]).or_insert(d);
            }
        } else if e.header.type_id == dict_type
            && let Some(d) = read(e.stream as usize, e.resource as usize, &e.header)
            && let Ok(dict) = crate::resource::variabledictionary::VariableDictionary::parse(&d)
        {
            for v in dict.variables {
                entries.insert(v.hash.0, string_id(&v.name));
                if seen_vars.insert(v.name.to_ascii_lowercase()) {
                    variables.push((v.name, v.value as i32));
                }
            }
        }
    }
    if let Some(ws) = ws {
        for c in ws.changes() {
            if c.is_added()
                && c.key.type_id == TYPE_LUA
                && wanted.contains(&c.key.ids[3])
                && let Ok(d) = ws.store().get(&c.payload)
            {
                chunks.insert(c.key.ids[3], d);
            }
        }
    }
    let around = checkpoints_around(game, index, ws, spec, &groups);
    Ok((
        RunInput {
            groups,
            chunks,
            variables,
            entries,
            around,
        },
        errors,
    ))
}

#[derive(Debug, Clone)]
struct Variable {
    name: Option<String>,
    value: i32,
    /// In a variable dictionary or set during the run.
    known: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Receiver {
    Actor(usize),
    Lua,
}

#[derive(Debug, Clone)]
enum Work {
    Send {
        from: Who,
        msg: Msg,
        target: Option<Guid>,
        depth: u32,
        /// The entry of the journal it follows from.
        cause: Option<u64>,
    },
    /// [`POST_SPAWN`] to objects that were just made.
    Spawned { actors: Vec<usize> },
    Deliver {
        to: Receiver,
        msg: Msg,
        from: Who,
        depth: u32,
        cause: Option<u64>,
    },
    VariableChanged {
        hash: u32,
        depth: u32,
        cause: Option<u64>,
    },
}

#[derive(Debug, Clone)]
enum Pending {
    Send {
        from: Who,
        msg: Msg,
        target: Option<Guid>,
        cause: Option<u64>,
        /// It outlives the queue being emptied (flag 4 of the game's queue).
        keep: bool,
    },
    Expire {
        actor: usize,
        generation: u32,
        cause: Option<u64>,
    },
    Input(Input),
}

/// A run of the logic of a scope.
pub struct Run {
    actors: Vec<Actor>,
    listeners: HashMap<u32, Vec<usize>>,
    /// Message names by hash (as first written in the scope).
    names: HashMap<u32, String>,
    time: f64,
    stack: Vec<Work>,
    pending: BTreeMap<(u64, u64), (f64, Pending)>,
    pending_seq: u64,
    variables: BTreeMap<u32, Variable>,
    checkpoint: Option<i32>,
    /// The current checkpoint, when it is an object of the run.
    checkpoint_actor: Option<usize>,
    /// Family (hash) each building belongs to, as far as inputs said.
    owners: HashMap<i32, u32>,
    /// Number of the last subscription.
    subscribed: u64,
    /// The entry the work being done follows from.
    cause: Option<u64>,
    seed: u32,
    journal: Vec<Entry>,
    steps: u64,
    breakpoints: HashSet<Breakpoint>,
    lua: Option<Sim>,
    chunks: HashMap<u32, Vec<u8>>,
    options: RunOptions,
    /// Hash of the text of the goal on the screen, when the running game
    /// told it ([`state`]); 0 — none is.
    on_screen: Option<u32>,
}

fn hex(h: u32) -> String {
    format!("{h:08x}")
}

fn time_key(t: f64) -> u64 {
    // Non-negative times: the bits of an f64 order like the numbers.
    t.max(0.0).to_bits()
}

impl Run {
    /// A run of the SimGroups of `input`.
    pub fn new(input: RunInput, options: RunOptions) -> Self {
        let schema = LogicSchema::gf2();
        let mut actors = Vec::new();
        let mut names: HashMap<u32, String> = HashMap::new();
        let mut var_names: Vec<(u32, String)> = Vec::new();
        let around = input.around.iter().map(|(g, only)| (g, Some(only)));
        for (g, only) in input.groups.iter().map(|g| (g, None)).chain(around) {
            for (i, o) in g.group.objects.iter().enumerate() {
                if only.is_some_and(|l: &Vec<usize>| !l.contains(&i)) {
                    continue;
                }
                let class = o.class_name().map_or_else(
                    || {
                        schema
                            .class_name(o.class)
                            .map_or_else(|| format!("{:08x}", o.class), str::to_owned)
                    },
                    str::to_owned,
                );
                for op in schema.object_pins(&g.group, o) {
                    if matches!(op.attr.pin, PinKind::In | PinKind::Out)
                        && let Some(Value::String(s)) = &op.value
                        && !s.is_empty()
                    {
                        names.entry(string_id(s)).or_insert_with(|| s.clone());
                    }
                }
                if let Some(Value::String(s)) = g.group.attr(o, model::class::VARIABLE_SWITCH, 2)
                    && !s.is_empty()
                {
                    var_names.push((string_id(s), s.clone()));
                }
                let a = Attrs {
                    group: &g.group,
                    object: o,
                };
                let mut model = model::build(&class, &a);
                model.name_variables(&input.entries);
                let mut listens = model::listened(schema, &g.group, o);
                for m in model.implicit() {
                    if !listens.iter().any(|(x, _)| x.hash == m.hash) {
                        listens.push((m, "(implicit)".to_owned()));
                    }
                }
                if listens.is_empty() && model.is_black_box() {
                    continue;
                }
                let gaps = coverage::gaps(&model, &class, &a, &input.chunks);
                let text_id = why::text_id(&class, &a);
                actors.push(Actor {
                    location: g.location,
                    object: i,
                    stream: g.stream.clone(),
                    guid: o.guid,
                    class,
                    name: g.group.object_name(o).unwrap_or_default().to_owned(),
                    position: g.group.transform(o).map(|m| [m[3][0], m[3][1], m[3][2]]),
                    text_id,
                    listens,
                    sends: model::sent(schema, &g.group, o),
                    model,
                    gaps,
                    outside: only.is_some(),
                    here: Here::Yes,
                    deaf: false,
                    manual: Vec::new(),
                    order: actors.len() as u64 + 1,
                });
            }
        }
        let mut listeners: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, a) in actors.iter().enumerate() {
            for (m, _) in &a.listens {
                listeners.entry(m.hash).or_default().push(i);
            }
        }
        let mut variables = BTreeMap::new();
        for (name, value) in &input.variables {
            variables.insert(
                string_id(name),
                Variable {
                    name: Some(name.clone()),
                    value: *value,
                    known: true,
                },
            );
        }
        for (h, name) in var_names {
            variables
                .entry(h)
                .or_insert(Variable {
                    name: None,
                    value: 0,
                    known: false,
                })
                .name
                .get_or_insert(name);
        }
        // The attribute reader of a VariableOperator makes its variable with
        // the value 0 when no dictionary has it (`0x00442170`).
        for a in &actors {
            if let Model::VariableOperator {
                variable: Some(h), ..
            } = &a.model
            {
                variables
                    .entry(*h)
                    .or_insert(Variable {
                        name: None,
                        value: 0,
                        known: false,
                    })
                    .known = true;
            }
        }
        let lua = options.lua.then(|| {
            let sim = Sim::new();
            sim.state.borrow_mut().external_bus = true;
            sim
        });
        let subscribed = actors.len() as u64;
        Self {
            actors,
            listeners,
            names,
            time: 0.0,
            stack: Vec::new(),
            pending: BTreeMap::new(),
            pending_seq: 0,
            variables,
            checkpoint: None,
            checkpoint_actor: None,
            owners: HashMap::new(),
            subscribed,
            cause: None,
            seed: options.seed,
            journal: Vec::new(),
            steps: 0,
            breakpoints: HashSet::new(),
            lua,
            chunks: input.chunks,
            options,
            on_screen: None,
        }
    }

    pub fn actors(&self) -> &[Actor] {
        &self.actors
    }

    pub fn journal(&self) -> &[Entry] {
        &self.journal
    }

    /// Game time, seconds.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// Steps done.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    pub fn checkpoint(&self) -> Option<i32> {
        self.checkpoint
    }

    /// Variables: name (or hash), value, whether a dictionary or the run
    /// knows it.
    pub fn variables(&self) -> Vec<(String, i32, bool)> {
        self.variables
            .iter()
            .map(|(h, v)| (v.name.clone().unwrap_or_else(|| hex(*h)), v.value, v.known))
            .collect()
    }

    /// Hashes of the messages the scope's objects send or hear.
    pub fn scope_messages(&self) -> HashSet<u32> {
        self.names.keys().copied().collect()
    }

    /// The name of a message, when the scope writes it.
    pub fn message_name(&self, hash: u32) -> Option<&str> {
        self.names.get(&hash).map(String::as_str)
    }

    /// What waits in the queue: time and text, in order.
    pub fn pending(&self) -> Vec<(f64, String)> {
        let mut out: Vec<(f64, String)> = self
            .pending
            .values()
            .map(|(t, p)| {
                (
                    *t,
                    match p {
                        Pending::Send { from, msg, .. } => format!("{} → {}", from.label, msg.name),
                        Pending::Expire { actor, .. } => {
                            format!("{} expires", self.actors[*actor].label())
                        }
                        Pending::Input(i) => format!("input {}", i.text()),
                    },
                )
            })
            .collect();
        if let Some(t) = self.lua.as_ref().and_then(Sim::next_timer) {
            out.push((t, "Lua timer".to_owned()));
            out.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        out
    }

    /// Forgets the messages that wait for their time, as the game does while
    /// the player respawns (`0x00440B80`); timers go on.
    pub fn forget_delayed(&mut self) {
        self.pending
            .retain(|_, (_, p)| !matches!(p, Pending::Send { keep: false, .. }));
    }

    /// Messages waiting to be delivered now (synchronous sends).
    pub fn waiting(&self) -> usize {
        self.stack.len()
    }

    /// Objects that match a selector: GUID (braced or 32 hex digits),
    /// `#<actor>`, `<stream>#<resource>:<object>`, the label, or the name (`CMD_SetName`,
    /// letter case ignored).
    pub fn find(&self, selector: &str) -> Vec<usize> {
        let s = selector.trim();
        if let Some(n) = s.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
            return if n < self.actors.len() {
                vec![n]
            } else {
                Vec::new()
            };
        }
        if let Some(g) = crate::live::proto::parse_guid(s) {
            let g = Guid(g);
            return (0..self.actors.len())
                .filter(|&i| self.actors[i].guid == g)
                .collect();
        }
        if let Some((stream, rest)) = s.rsplit_once('#')
            && let Some((r, o)) = rest.split_once(':')
            && let (Ok(r), Ok(o)) = (r.parse::<usize>(), o.parse::<usize>())
        {
            return (0..self.actors.len())
                .filter(|&i| {
                    let a = &self.actors[i];
                    a.stream.eq_ignore_ascii_case(stream)
                        && a.location.resource == r
                        && a.object == o
                })
                .collect();
        }
        (0..self.actors.len())
            .filter(|&i| {
                let a = &self.actors[i];
                // An object without a name is shown by its label.
                a.name.eq_ignore_ascii_case(s) || a.label().eq_ignore_ascii_case(s)
            })
            .collect()
    }

    /// The actor of a SimGroup object.
    pub fn actor_of(&self, location: Location, object: usize) -> Option<usize> {
        self.actors
            .iter()
            .position(|a| a.location == location && a.object == object)
    }

    /// Adds a manual reaction; returns the objects it was given to.
    pub fn add_reaction(&mut self, r: &ManualReaction) -> Vec<usize> {
        let found = self.find(&r.object);
        let send: Vec<Out> = r
            .send
            .iter()
            .filter(|o| !o.message.is_empty())
            .map(|o| Out {
                msg: Msg::new(&o.message),
                delay: o.delay.max(0.0),
            })
            .collect();
        for &i in &found {
            self.actors[i].manual.push(ManualSend {
                on: r.on.as_deref().filter(|s| !s.is_empty()).map(Msg::new),
                send: send.clone(),
            });
        }
        found
    }

    /// Removes the manual reactions of an object.
    pub fn clear_reactions(&mut self, actor: usize) {
        if let Some(a) = self.actors.get_mut(actor) {
            a.manual.clear();
        }
    }

    pub fn breakpoints(&self) -> &HashSet<Breakpoint> {
        &self.breakpoints
    }

    /// Switches a breakpoint on or off; returns whether it is on now.
    pub fn toggle_breakpoint(&mut self, b: Breakpoint) -> bool {
        if self.breakpoints.remove(&b) {
            false
        } else {
            self.breakpoints.insert(b);
            true
        }
    }

    /// Puts an input at game time `at` (now, if earlier).
    pub fn schedule(&mut self, at: f64, input: Input) {
        let at = at.max(self.time);
        self.push_pending(at, Pending::Input(input));
    }

    fn push_pending(&mut self, at: f64, p: Pending) {
        self.pending_seq += 1;
        self.pending
            .insert((time_key(at), self.pending_seq), (at, p));
    }

    fn log(&mut self, what: What) -> u64 {
        let seq = self.journal.len() as u64 + 1;
        self.journal.push(Entry {
            seq,
            step: self.steps,
            time: self.time,
            what,
        });
        seq
    }

    fn breaks_before(&self, w: &Work) -> Option<String> {
        match w {
            Work::Send { msg, .. } if self.breakpoints.contains(&Breakpoint::Message(msg.hash)) => {
                Some(format!("message {}", msg.name))
            }
            Work::Deliver {
                to: Receiver::Actor(i),
                msg,
                ..
            } if self.breakpoints.contains(&Breakpoint::Object(*i)) => {
                Some(format!("{} gets {}", self.actors[*i].label(), msg.name))
            }
            _ => None,
        }
    }

    /// Game time of the next queued event, Lua timers included.
    fn next_due(&self) -> Option<(f64, bool)> {
        let queued = self.pending.values().next().map(|(t, _)| *t);
        let lua = self.lua.as_ref().and_then(Sim::next_timer);
        match (queued, lua) {
            (Some(q), Some(l)) if l < q => Some((l, true)),
            (Some(q), _) => Some((q, false)),
            (None, Some(l)) => Some((l.max(self.time), true)),
            (None, None) => None,
        }
    }

    /// One step: deliver one message (or send one), or move the time to the
    /// next queued event and handle it.
    pub fn step(&mut self) -> StepOutcome {
        self.step_inner(false, None)
    }

    fn step_inner(&mut self, check_break: bool, limit: Option<f64>) -> StepOutcome {
        if self.stack.is_empty() {
            let Some((due, lua)) = self.next_due() else {
                return StepOutcome::Idle;
            };
            if limit.is_some_and(|l| due > l) {
                return StepOutcome::Idle;
            }
            if lua {
                self.steps += 1;
                self.cause = None;
                let dt = (due - self.time).max(0.0);
                let works = self.lua_call(0, |sim| sim.advance(dt).map(|()| None));
                self.time = due.max(self.time);
                self.push_works(works);
                return StepOutcome::Did;
            }
            let (&key, _) = self.pending.iter().next().expect("next_due saw it");
            let (t, p) = self.pending.remove(&key).expect("present");
            self.time = t.max(self.time);
            match p {
                Pending::Send {
                    from,
                    msg,
                    target,
                    cause,
                    ..
                } => self.stack.push(Work::Send {
                    from,
                    msg,
                    target,
                    depth: 0,
                    cause,
                }),
                Pending::Expire {
                    actor,
                    generation,
                    cause,
                } => {
                    self.steps += 1;
                    self.cause = cause;
                    self.expire(actor, generation);
                    return StepOutcome::Did;
                }
                Pending::Input(input) => {
                    self.steps += 1;
                    self.apply_input(input);
                    return StepOutcome::Did;
                }
            }
        }
        let Some(w) = self.stack.last() else {
            return StepOutcome::Idle;
        };
        if check_break && self.breaks_before(w).is_some() {
            return StepOutcome::Break;
        }
        let w = self.stack.pop().expect("present");
        self.steps += 1;
        match w {
            Work::Send {
                from,
                msg,
                target,
                depth,
                cause,
            } => {
                self.cause = cause;
                self.send(from, msg, target, depth);
            }
            Work::Spawned { actors } => self.spawned(&actors),
            Work::Deliver {
                to,
                msg,
                from,
                depth,
                cause,
            } => {
                self.cause = cause;
                self.deliver(to, msg, from, depth);
            }
            Work::VariableChanged { hash, depth, cause } => {
                self.cause = cause;
                self.variable_changed(hash, depth);
            }
        }
        StepOutcome::Did
    }

    /// Runs until `until`, a breakpoint or `max_steps` steps.
    pub fn run(&mut self, until: Until, max_steps: usize) -> Stop {
        let limit = match until {
            Until::Time(t) => Some(t),
            _ => None,
        };
        let mut done = 0usize;
        loop {
            if done >= max_steps {
                return Stop::Limit;
            }
            let before = self.journal.len();
            match self.step_inner(done > 0, limit) {
                StepOutcome::Idle => {
                    if let Some(t) = limit {
                        self.time = self.time.max(t);
                        return Stop::Time;
                    }
                    return Stop::Idle;
                }
                StepOutcome::Break => {
                    let what = self
                        .stack
                        .last()
                        .and_then(|w| self.breaks_before(w))
                        .unwrap_or_default();
                    return Stop::Breakpoint(what);
                }
                StepOutcome::Did => {}
            }
            done += 1;
            match until {
                Until::Steps(n) if done >= n => return Stop::Steps,
                Until::Message
                    if self.journal[before..]
                        .iter()
                        .any(|e| matches!(e.what, What::Send { .. })) =>
                {
                    return Stop::Message;
                }
                _ => {}
            }
        }
    }

    fn send(&mut self, from: Who, msg: Msg, target: Option<Guid>, depth: u32) {
        let mut heard: Vec<usize> = self
            .listeners
            .get(&msg.hash)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&i| {
                let a = &self.actors[i];
                a.here == Here::Yes
                    && target.is_none_or(|g| a.guid == g)
                    && (a.model.hears(msg.hash) || !a.manual.is_empty())
            })
            .collect();
        // The last to subscribe stands at the head of the list
        // (`0x00409090`): seen in the game, `docs/analysis/game-bench.md`
        // §91.
        heard.sort_by_key(|&i| std::cmp::Reverse(self.actors[i].order));
        self.send_to(from, msg, target, depth, heard);
    }

    /// Objects that were just made get [`POST_SPAWN`], one by one
    /// (`0x00408BF0`), in the order of the file.
    fn spawned(&mut self, actors: &[usize]) {
        let hash = string_id(POST_SPAWN);
        let heard: Vec<usize> = actors
            .iter()
            .copied()
            .filter(|&i| {
                self.actors[i].here == Here::Yes
                    && self.actors[i].listens.iter().any(|(m, _)| m.hash == hash)
            })
            .collect();
        self.cause = None;
        self.send_to(Who::engine(), Msg::new(POST_SPAWN), None, 0, heard);
    }

    fn send_to(
        &mut self,
        from: Who,
        msg: Msg,
        target: Option<Guid>,
        depth: u32,
        heard: Vec<usize>,
    ) {
        let mut to: Vec<Receiver> = heard.into_iter().map(Receiver::Actor).collect();
        if target.is_none() && self.lua.as_ref().is_some_and(|l| l.listens(&msg.name)) {
            to.push(Receiver::Lua);
        }
        let engine = to.is_empty() && LogicSchema::gf2().engine_message(msg.hash).is_some();
        self.names
            .entry(msg.hash)
            .or_insert_with(|| msg.name.clone());
        let who: Vec<Who> = to
            .iter()
            .map(|r| match r {
                Receiver::Actor(i) => self.actors[*i].who(*i),
                Receiver::Lua => Who::lua(None),
            })
            .collect();
        let cause = self.cause;
        let sent = self.log(What::Send {
            from: from.clone(),
            message: msg.name.clone(),
            hash: hex(msg.hash),
            to: who,
            target: target.map(|g| g.to_string()),
            engine,
            depth,
            cause,
        });
        if depth >= self.options.max_depth {
            self.log(What::Warning {
                text: format!(
                    "{} sent {} levels deep without a delay: a loop (the game would overflow its stack); not delivered",
                    msg.name, depth
                ),
            });
            return;
        }
        for r in to.into_iter().rev() {
            self.stack.push(Work::Deliver {
                to: r,
                msg: msg.clone(),
                from: from.clone(),
                depth,
                cause: Some(sent),
            });
        }
    }

    fn context_parts(&mut self) -> (f64, Option<i32>, Option<Guid>) {
        (
            self.time,
            self.checkpoint,
            self.checkpoint_actor.map(|i| self.actors[i].guid),
        )
    }

    fn deliver(&mut self, to: Receiver, msg: Msg, from: Who, depth: u32) {
        let i = match to {
            Receiver::Lua => {
                let name = msg.name.clone();
                self.log(What::Deliver {
                    to: Who::lua(None),
                    message: msg.name.clone(),
                    from,
                    took: Took::Known,
                    reaction: "the scripts' receivers run".to_owned(),
                    why: None,
                });
                let works = self.lua_call(depth, move |sim| sim.send(&name).map(|()| None));
                self.push_works(works);
                return;
            }
            Receiver::Actor(i) => i,
        };
        let (time, checkpoint, checkpoint_guid) = self.context_parts();
        let vars = &self.variables;
        let owners = &self.owners;
        let owner = |b: i32| owners.get(&b).copied();
        let seed = &mut self.seed;
        let lookup = |h: u32| vars.get(&h).map_or((0, false), |v| (v.value, v.known));
        let mut rand = || model::msvc_rand(seed);
        let mut ctx = Context {
            time,
            variable: &lookup,
            checkpoint,
            checkpoint_guid,
            owner: &owner,
            rand: &mut rand,
        };
        let actor = &mut self.actors[i];
        if actor.here != Here::Yes {
            // Taken away between the send and its turn.
            return;
        }
        let mut reaction = actor.model.handle(msg.hash, &mut ctx);
        if !self.options.rolls
            && matches!(actor.model, Model::TriggerRandom { .. })
            && !reaction.actions.is_empty()
        {
            reaction.actions.clear();
            reaction.text = "picks by chance: the game tells what".into();
        }
        let mut took = if reaction.unknown {
            Took::Unknown
        } else if actor.gaps.is_empty() {
            Took::Known
        } else {
            Took::Partly
        };
        let manual: Vec<&Out> = actor
            .manual
            .iter()
            .filter(|m| m.on.as_ref().is_none_or(|o| o.hash == msg.hash))
            .flat_map(|m| &m.send)
            .collect();
        if !manual.is_empty() {
            let text = manual
                .iter()
                .map(|o| o.msg.name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            if took == Took::Unknown {
                reaction.text = format!("manual: sends {text}");
                took = Took::Manual;
            } else {
                reaction.text.push_str(&format!("; manual: sends {text}"));
            }
            for o in manual {
                reaction.actions.push(Action::Send {
                    msg: o.msg.clone(),
                    delay: o.delay,
                    target: None,
                });
            }
        }
        let me = actor.who(i);
        let why = matches!(took, Took::Partly | Took::Unknown)
            .then(|| {
                actor
                    .gaps
                    .iter()
                    .map(Gap::text)
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .filter(|t| !t.is_empty());
        self.log(What::Deliver {
            to: me.clone(),
            message: msg.name.clone(),
            from,
            took,
            reaction: reaction.text.clone(),
            why,
        });
        if let Some(hash) = reaction.no_variable {
            let name = self
                .variables
                .get(&hash)
                .and_then(|v| v.name.clone())
                .unwrap_or_else(|| hex(hash));
            self.log(What::Warning {
                text: format!(
                    "{}: the game has no variable `{name}` (no dictionary in the scope holds \
                     it and no VariableOperator makes it): the object switches itself off",
                    me.label
                ),
            });
        }
        self.act(i, me, reaction.actions, depth);
    }

    /// Carries out the actions of a reaction of actor `i`: the synchronous
    /// ones go on the stack in order (the first is done first).
    fn act(&mut self, i: usize, me: Who, actions: Vec<Action>, depth: u32) {
        let mut works = Vec::new();
        let cause = self.cause;
        for a in actions {
            match a {
                Action::Current(number) => {
                    self.checkpoint = Some(number);
                    self.checkpoint_actor = Some(i);
                    if !self.options.streams_at_once {
                        continue;
                    }
                    let target = Some(self.actors[i].guid);
                    self.push_pending(
                        self.time + model::NEXT_FRAME,
                        Pending::Send {
                            from: Who::engine(),
                            msg: Msg::new(model::STREAMS_LOADED),
                            target,
                            cause,
                            keep: true,
                        },
                    );
                }
                Action::Remove(targets) => {
                    for a in &mut self.actors {
                        if targets.contains(&a.guid) && a.here == Here::Yes {
                            a.here = Here::Removed;
                        }
                    }
                }
                Action::Send { msg, delay, target } => {
                    if delay > 0.0 {
                        let due = self.time + delay;
                        self.log(What::Schedule {
                            from: me.clone(),
                            message: msg.name.clone(),
                            due,
                        });
                        self.push_pending(
                            due,
                            Pending::Send {
                                from: me.clone(),
                                msg,
                                target,
                                cause,
                                keep: false,
                            },
                        );
                    } else {
                        works.push(Work::Send {
                            from: me.clone(),
                            msg,
                            target,
                            depth: depth + 1,
                            cause,
                        });
                    }
                }
                Action::SetVariable { hash, value } => {
                    self.set_variable(hash, None, value, me.clone());
                    works.push(Work::VariableChanged {
                        hash,
                        depth: depth + 1,
                        cause,
                    });
                }
                Action::Timer { due, generation } => {
                    self.push_pending(
                        due,
                        Pending::Expire {
                            actor: i,
                            generation,
                            cause,
                        },
                    );
                }
                Action::LuaStart => works.extend(self.lua_start(i, depth)),
                Action::LuaStop => works.extend(self.lua_stop(i, depth)),
            }
        }
        self.push_works(works);
    }

    /// Puts synchronous work on the stack so that the first is done first.
    fn push_works(&mut self, works: Vec<Work>) {
        for w in works.into_iter().rev() {
            self.stack.push(w);
        }
    }

    fn set_variable(&mut self, hash: u32, name: Option<&str>, value: i32, by: Who) {
        let v = self.variables.entry(hash).or_insert(Variable {
            name: None,
            value: 0,
            known: false,
        });
        if v.name.is_none() {
            v.name = name.map(str::to_owned);
        }
        let old = v.value;
        v.value = value;
        v.known = true;
        let name = v.name.clone().unwrap_or_else(|| hex(hash));
        self.log(What::Variable {
            name,
            hash: hex(hash),
            old,
            value,
            by,
        });
    }

    fn variable_changed(&mut self, hash: u32, depth: u32) {
        let watchers: Vec<usize> = (0..self.actors.len())
            .filter(|&i| {
                self.actors[i].here == Here::Yes && self.actors[i].model.watching() == Some(hash)
            })
            .collect();
        let name = self
            .variables
            .get(&hash)
            .and_then(|v| v.name.clone())
            .unwrap_or_else(|| hex(hash));
        for i in watchers {
            let (time, checkpoint, checkpoint_guid) = self.context_parts();
            let vars = &self.variables;
            let owners = &self.owners;
            let owner = |b: i32| owners.get(&b).copied();
            let seed = &mut self.seed;
            let lookup = |h: u32| vars.get(&h).map_or((0, false), |v| (v.value, v.known));
            let mut rand = || model::msvc_rand(seed);
            let mut ctx = Context {
                time,
                variable: &lookup,
                checkpoint,
                checkpoint_guid,
                owner: &owner,
                rand: &mut rand,
            };
            let r = self.actors[i].model.check(&mut ctx);
            if r.text.is_empty() {
                continue;
            }
            let me = self.actors[i].who(i);
            self.log(What::Deliver {
                to: me.clone(),
                message: format!("({name} changed)"),
                from: Who::engine(),
                took: Took::Known,
                reaction: r.text,
                why: None,
            });
            self.act(i, me, r.actions, depth);
        }
    }

    fn expire(&mut self, actor: usize, generation: u32) {
        let Model::MissionTimer {
            state, on_expired, ..
        } = &mut self.actors[actor].model
        else {
            return;
        };
        match state {
            TimerState::Running { generation: g, .. } if *g == generation => {}
            _ => return,
        }
        *state = TimerState::Idle;
        let send = on_expired.clone();
        let me = self.actors[actor].who(actor);
        self.log(What::Deliver {
            to: me.clone(),
            message: "(timer)".to_owned(),
            from: Who::engine(),
            took: Took::Known,
            reaction: match &send {
                Some(m) => format!("expires: sends {}", m.name),
                None => "expires".to_owned(),
            },
            why: None,
        });
        if let Some(msg) = send {
            self.stack.push(Work::Send {
                from: me,
                msg,
                target: None,
                depth: 0,
                cause: self.cause,
            });
        }
    }

    /// The objects of `actors` are made: scripts of flag 1 start, then each
    /// gets [`POST_SPAWN`].
    fn make(&mut self, actors: Vec<usize>) {
        let mut works = Vec::new();
        for &i in &actors {
            if matches!(self.actors[i].model, Model::LuaScript { on_load: true, .. }) {
                let me = self.actors[i].who(i);
                self.log(What::Deliver {
                    to: me,
                    message: "(load)".to_owned(),
                    from: Who::engine(),
                    took: Took::Known,
                    reaction: "starts the script at load".to_owned(),
                    why: None,
                });
                works.extend(self.lua_start(i, 0));
            }
        }
        works.push(Work::Spawned { actors });
        self.push_works(works);
    }

    /// Indices of the actors whose stream is `name`.
    fn of_stream(&self, name: &str) -> Vec<usize> {
        let name = crate::live::record::stream_name(name);
        (0..self.actors.len())
            .filter(|&i| crate::live::record::stream_name(&self.actors[i].stream) == name)
            .collect()
    }

    /// Puts every object out of the game: they come back with
    /// [`Input::Stream`] or [`Self::loaded_before`].
    pub fn unload_all(&mut self) {
        for a in &mut self.actors {
            a.here = Here::NotLoaded;
        }
    }

    /// The objects of a stream were in the game before the run began.
    pub fn loaded_before(&mut self, stream: &str) {
        let found = self.of_stream(stream);
        self.settle(&found);
    }

    fn settle(&mut self, actors: &[usize]) {
        for &i in actors {
            let vars = &self.variables;
            let lookup = |h: u32| vars.get(&h).map_or((0, false), |v| (v.value, v.known));
            self.actors[i].model.loaded_before(&lookup);
            self.actors[i].here = Here::Yes;
        }
    }

    /// Sets a variable without telling anybody: the state a run starts from.
    pub fn start_variable(&mut self, hash: u32, value: i32) {
        let v = self.variables.entry(hash).or_insert(Variable {
            name: None,
            value,
            known: true,
        });
        v.value = value;
        v.known = true;
    }

    /// The value of a variable by the hash of its name.
    pub fn variable(&self, hash: u32) -> Option<i32> {
        self.variables
            .get(&hash)
            .filter(|v| v.known)
            .map(|v| v.value)
    }

    /// The name of a variable by its hash.
    pub fn variable_name(&self, hash: u32) -> Option<&str> {
        self.variables.get(&hash).and_then(|v| v.name.as_deref())
    }

    /// Family (hash) a building belongs to, as far as the inputs said.
    pub fn owner(&self, building: i32) -> Option<u32> {
        self.owners.get(&building).copied()
    }

    fn apply_input(&mut self, input: Input) {
        self.cause = None;
        let entry = self.log(What::Input { text: input.text() });
        self.cause = Some(entry);
        match input {
            Input::Loaded => {
                let all: Vec<usize> = (0..self.actors.len()).collect();
                self.settle(&all);
            }
            Input::Stream(name) => {
                let found = self.of_stream(&name);
                for &i in &found {
                    self.subscribed += 1;
                    self.actors[i].order = self.subscribed;
                    self.actors[i].here = Here::Yes;
                }
                self.make(found);
            }
            Input::Unload(name) => {
                for i in self.of_stream(&name) {
                    if self.actors[i].here == Here::Yes {
                        self.actors[i].here = Here::NotLoaded;
                    }
                }
            }
            Input::Restart => {
                let Some(i) = self.checkpoint_actor else {
                    self.log(What::Warning {
                        text: "restart: no checkpoint of the scope is current".to_owned(),
                    });
                    return;
                };
                // The player is moved: the queue of delays is emptied, the
                // checkpoint gets its streams, then the player is back
                // (docs/analysis/story.md §3.5).
                self.forget_delayed();
                let r = self.actors[i].model.restart();
                let me = self.actors[i].who(i);
                self.log(What::Deliver {
                    to: me.clone(),
                    message: "(restart)".to_owned(),
                    from: Who::engine(),
                    took: Took::Known,
                    reaction: r.text,
                    why: None,
                });
                self.act(i, me, r.actions, 0);
                self.push_pending(
                    self.time + 2.0 * model::NEXT_FRAME,
                    Pending::Send {
                        from: Who::engine(),
                        msg: Msg::new(model::PLAYER_BACK),
                        target: None,
                        cause: Some(entry),
                        keep: true,
                    },
                );
            }
            Input::Owner(building, family) => {
                self.owners.insert(building, family_hash(&family));
                let mut works = Vec::new();
                for i in 0..self.actors.len() {
                    let Model::TestOwnership {
                        building: b,
                        on_change: true,
                        ..
                    } = &self.actors[i].model
                    else {
                        continue;
                    };
                    if *b != building || self.actors[i].here != Here::Yes {
                        continue;
                    }
                    let owners = &self.owners;
                    let r = self.actors[i].model.owned(&|b| owners.get(&b).copied());
                    let me = self.actors[i].who(i);
                    self.log(What::Deliver {
                        to: me.clone(),
                        message: "iMsgBuildingChangedOwner".to_owned(),
                        from: Who::engine(),
                        took: Took::Known,
                        reaction: r.text,
                        why: None,
                    });
                    for a in r.actions {
                        if let Action::Send { msg, target, .. } = a {
                            works.push(Work::Send {
                                from: me.clone(),
                                msg,
                                target,
                                depth: 0,
                                cause: Some(entry),
                            });
                        }
                    }
                }
                works.push(Work::Send {
                    from: Who::engine(),
                    msg: Msg::new("iNeoMsgBuildingChangedOwner"),
                    target: None,
                    depth: 0,
                    cause: Some(entry),
                });
                self.push_works(works);
            }
            Input::Load => {
                let here: Vec<usize> = (0..self.actors.len())
                    .filter(|&i| self.actors[i].here == Here::Yes)
                    .collect();
                self.make(here);
            }
            Input::Message(m) => self.stack.push(Work::Send {
                from: Who::input(),
                msg: Msg::new(&m),
                target: None,
                depth: 0,
                cause: Some(entry),
            }),
            Input::Enter(sel) => self.enter(&sel, true),
            Input::Exit(sel) => self.enter(&sel, false),
            Input::Variable(name, value) => {
                let h = string_id(&name);
                self.set_variable(h, Some(&name), value, Who::input());
                self.stack.push(Work::VariableChanged {
                    hash: h,
                    depth: 0,
                    cause: Some(entry),
                });
            }
            Input::Checkpoint(n) => {
                self.checkpoint = Some(n);
                self.checkpoint_actor = self.actors.iter().position(
                    |a| matches!(a.model, Model::Checkpoint { number, .. } if number == n),
                );
            }
        }
    }

    /// The player enters (or leaves) the trigger volumes `sel`.
    fn enter(&mut self, sel: &str, enter: bool) {
        let found: Vec<usize> = self
            .find(sel)
            .into_iter()
            .filter(|&i| {
                self.actors[i].here == Here::Yes
                    && matches!(self.actors[i].model, Model::Trigger { .. })
            })
            .collect();
        if found.is_empty() {
            self.log(What::Warning {
                text: format!("no trigger volume {sel:?} in the scope"),
            });
        }
        let mut works = Vec::new();
        for i in found {
            let Model::Trigger {
                on_enter,
                on_exit,
                on_leave,
                remaining,
                switch,
                ..
            } = &mut self.actors[i].model
            else {
                continue;
            };
            // A touch sensor with `on_leave` sends its message when the
            // touch ends; an enter/exit trigger has a message for each.
            let out = match (enter, *on_leave) {
                (true, false) | (false, true) => on_enter.clone(),
                (true, true) => None,
                (false, false) => on_exit.clone().map(|msg| Out { msg, delay: 0.0 }),
            };
            // The send count of a touch sensor: at 0 the object asks to be
            // removed (`0x004C1260`).
            let mut used_up = false;
            if out.is_some()
                && *switch != Switch::Off
                && let Some(left) = remaining
            {
                *left = left.saturating_sub(1);
                if *left == 0 {
                    *switch = Switch::Off;
                    used_up = true;
                }
            }
            let switch = if used_up { Switch::On } else { *switch };
            let me = self.actors[i].who(i);
            let what = if enter {
                "the player enters"
            } else {
                "the player leaves"
            };
            if switch == Switch::Off {
                self.log(What::Deliver {
                    to: me,
                    message: format!("({what})"),
                    from: Who::input(),
                    took: Took::Known,
                    reaction: "switched off: nothing".to_owned(),
                    why: None,
                });
                continue;
            }
            let note = if switch == Switch::Unknown {
                " (switch state not known: taken as on)"
            } else {
                ""
            };
            self.log(What::Deliver {
                to: me.clone(),
                message: format!("({what})"),
                from: Who::input(),
                took: Took::Known,
                reaction: match &out {
                    Some(o) if used_up => {
                        format!("sends {}; used up (max_fires reached)", o.msg.name)
                    }
                    Some(o) => format!("sends {}{note}", o.msg.name),
                    None => format!("nothing to send{note}"),
                },
                why: None,
            });
            if let Some(o) = out {
                if o.delay > 0.0 {
                    let due = self.time + o.delay;
                    self.log(What::Schedule {
                        from: me.clone(),
                        message: o.msg.name.clone(),
                        due,
                    });
                    self.push_pending(
                        due,
                        Pending::Send {
                            from: me,
                            msg: o.msg,
                            target: None,
                            cause: self.cause,
                            keep: false,
                        },
                    );
                } else {
                    works.push(Work::Send {
                        from: me,
                        msg: o.msg,
                        target: None,
                        depth: 0,
                        cause: self.cause,
                    });
                }
            }
        }
        self.push_works(works);
    }

    // --- Lua ---------------------------------------------------------------

    /// Calls into the scripts and turns what they did into journal entries
    /// and work: messages they sent go out after the call returns (in the
    /// game `SendMessage` is synchronous: see `docs/logic-graph.md` §9.6).
    fn lua_call<F>(&mut self, depth: u32, f: F) -> Vec<Work>
    where
        F: FnOnce(&mut Sim) -> Result<Option<String>>,
    {
        let Some(mut sim) = self.lua.take() else {
            return Vec::new();
        };
        sim.state.borrow_mut().time = self.time;
        sim.vm.steps = 0;
        for v in self.variables.values() {
            if let Some(n) = &v.name {
                sim.set_variable(n, LuaValue::Number(f64::from(v.value)));
            }
        }
        let result = f(&mut sim);
        let log = sim.take_log();
        let printed: Vec<String> = std::mem::take(&mut sim.vm.printed);
        self.lua = Some(sim);
        let mut works = Vec::new();
        let lua = Who::lua(None);
        for e in log {
            match e {
                SimEvent::Message { message, .. } => {
                    works.push(Work::Send {
                        from: lua.clone(),
                        msg: Msg::new(&message),
                        target: None,
                        depth: depth + 1,
                        cause: self.cause,
                    });
                }
                SimEvent::Variable { name, value, .. } => {
                    let v = value.parse::<f64>().map_or(0, |x| x as i32);
                    let h = string_id(&name);
                    let changed = self.variables.get(&h).is_none_or(|x| x.value != v);
                    if changed {
                        self.set_variable(h, Some(&name), v, lua.clone());
                        works.push(Work::VariableChanged {
                            hash: h,
                            depth: depth + 1,
                            cause: self.cause,
                        });
                    }
                }
                SimEvent::Probe { file, .. } => {
                    self.log(What::Lua {
                        text: format!("loadfile({file:?})"),
                    });
                }
                SimEvent::Call { function, args, .. } => {
                    self.log(What::Lua {
                        text: format!("{function}({})", args.join(", ")),
                    });
                }
                SimEvent::Timer { callback, .. } => {
                    self.log(What::Lua {
                        text: format!("timer {callback}"),
                    });
                }
                SimEvent::Error { message, .. } => {
                    self.log(What::Lua {
                        text: format!("error: {message}"),
                    });
                }
            }
        }
        for p in printed {
            self.log(What::Lua {
                text: format!("print: {p}"),
            });
        }
        match result {
            Ok(Some(text)) => {
                self.log(What::Lua { text });
            }
            Ok(None) => {}
            Err(e) => {
                self.log(What::Lua {
                    text: format!("error (the game swallows it): {e}"),
                });
            }
        }
        works
    }

    fn lua_start(&mut self, i: usize, depth: u32) -> Vec<Work> {
        if self.lua.is_none() {
            self.log(What::Warning {
                text: "Lua is off in this run: the script does not start".to_owned(),
            });
            return Vec::new();
        }
        let Model::LuaScript {
            resource, script, ..
        } = &self.actors[i].model
        else {
            return Vec::new();
        };
        let (resource, script) = (*resource, script.clone());
        if let Some(name) = script {
            return self.lua_call(depth, move |sim| sim.start(&name).map(|()| None));
        }
        let Some(chunk) = resource.and_then(|id| self.chunks.get(&id).cloned()) else {
            self.log(What::Warning {
                text: format!(
                    "{}: lua resource {} not found — in the game the script silently does not run",
                    self.actors[i].label(),
                    resource.map_or_else(|| "(none)".to_owned(), hex)
                ),
            });
            return Vec::new();
        };
        let before: HashSet<String> = self
            .lua
            .as_ref()
            .map(|s| s.scripts().into_iter().collect())
            .unwrap_or_default();
        let mut works = self.lua_call(depth, |sim| sim.load(&chunk).map(|()| None));
        let new: Vec<String> = self
            .lua
            .as_ref()
            .map(|s| {
                s.scripts()
                    .into_iter()
                    .filter(|n| !before.contains(n))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(name) = new.first().cloned() {
            if let Model::LuaScript { script, .. } = &mut self.actors[i].model {
                *script = Some(name.clone());
            }
            self.log(What::Lua {
                text: format!("{name} loaded, startup"),
            });
            let registered = self
                .lua
                .as_ref()
                .is_some_and(|s| s.registered(&name, "startup"));
            if registered {
                works.extend(self.lua_call(depth, move |sim| sim.start(&name).map(|()| None)));
            }
        } else {
            self.log(What::Lua {
                text: "the chunk registered no functions (a library: nothing to start)".to_owned(),
            });
        }
        works
    }

    fn lua_stop(&mut self, i: usize, depth: u32) -> Vec<Work> {
        let Model::LuaScript {
            script: Some(name), ..
        } = &self.actors[i].model
        else {
            return Vec::new();
        };
        let name = name.clone();
        if !self
            .lua
            .as_ref()
            .is_some_and(|s| s.registered(&name, "shutdown"))
        {
            return Vec::new();
        }
        self.lua_call(depth, move |sim| sim.stop(&name).map(|()| None))
    }
}
