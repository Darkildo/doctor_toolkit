//! A look over a finished mission: every goal can be reached, it ends, it
//! fails and starts again, its texts and markers are there, and what a
//! loaded save does.
//!
//! The objects are found by the names of their messages (`<id>_…`), so a
//! mission changed in the logic graph afterwards is checked as it is now.
//! What the objects do is played by the dry run ([`crate::logic_graph::run`])
//! on the objects of the mission alone; the parts of the game it does not
//! model answer as docs/analysis/story.md describes them: a `Checkpoint`
//! says it has started, a `CheckpointFailure` starts it again, and the messages
//! that wait meanwhile are lost.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::Serialize;

use super::build::RESPAWNED;
use super::{GoalKind, MissionSpec, Signal, Start, bad, parse_guid};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::game_types::message::{self, MessageCatalog};
use crate::hash::string_id;
use crate::level::reach::Reach;
use crate::level::{Location, TYPE_SIMGROUP};
use crate::logic_graph::run::{
    Input, ManualOut, ManualReaction, Model, Run, RunInput, RunOptions, Switch, Until, What,
};
use crate::logic_graph::scope::{self, LoadedGroup};
use crate::logic_graph::{LogicSchema, PinKind, ScopeSpec};
use crate::resource::lh2::StringTable;
use crate::resource::logic::TYPE_VARIABLE_DICTIONARY;
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::resource::variabledictionary::VariableDictionary;
use crate::text;
use crate::workspace::Workspace;

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// How it works; also what is not verified in the game.
    Note,
    /// It works, but probably not as wanted.
    Warning,
    /// The mission cannot be played.
    Error,
}

/// What was found.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Kind {
    /// The start does not bring the first goal to the screen.
    DoesNotStart,
    /// Nothing the player can do ends the goal.
    GoalUnreachable { goal: usize },
    /// The goals are done, but the mission does not end.
    NoCompletion,
    /// The end does not set the saved variable.
    NotRemembered,
    /// The goal has no marker on the map.
    NoMarker { goal: usize },
    /// The marker of the goal is where nobody walks.
    GoalOffGraph { goal: usize, reach: Reach },
    /// A character of the mission does not get to where he is sent.
    NoWay { object: String, reach: Reach },
    /// The marker or the box stands at the origin of the level.
    NotPlaced { class: String, object: String },
    /// A text is in no string table of a language.
    NoText { what: String, tables: String },
    /// Another checkpoint of the game has the number.
    NumberTaken { number: i32, by: String },
    /// The number is between these checkpoints of the story.
    Between {
        number: i32,
        after: String,
        before: String,
    },
    /// The checkpoint is not in the root stream of the level.
    CheckpointOutsideRoot { stream: String },
    /// Loading the level makes the mission the current checkpoint, whatever
    /// the story is at.
    LoadReplacesStory,
    /// Nothing in the game sends a message the mission waits for.
    NeverSent { message: String },
    /// A release or door message lacks a listener in the checked groups.
    NoReceiver { message: String },
    /// Nothing fails the mission.
    CannotFail { checkpoint: bool },
    /// After the failure the mission does not come back.
    FailureStuck { by: String },
    /// Done, the mission starts again after a death or a loaded save.
    StartsAgain,
    /// A reward or a target is no object of the game.
    NoObject { guid: String, what: String },
    /// A dialogue the description names is not in the game.
    NoDialogue { name: String },
    /// A loaded save: the story mission starts from its first goal.
    SaveRestarts,
    /// A loaded save does not bring the first goal back.
    SaveStuck,
    /// A loaded save: a mission beside the story is not on any more.
    SaveForgets,
    /// A checkpoint with its objects in a stream of their own was not tried.
    OwnStreamNotVerified,
}

impl Kind {
    pub fn severity(&self) -> Severity {
        match self {
            Self::DoesNotStart
            | Self::GoalUnreachable { .. }
            | Self::NoCompletion
            | Self::NotPlaced { .. }
            | Self::NoText { .. }
            | Self::NumberTaken { .. }
            | Self::CheckpointOutsideRoot { .. }
            | Self::FailureStuck { .. }
            | Self::NoObject { .. }
            | Self::NoDialogue { .. }
            | Self::SaveStuck => Severity::Error,
            Self::NotRemembered
            | Self::NoMarker { .. }
            | Self::NoWay { .. }
            | Self::LoadReplacesStory
            | Self::NeverSent { .. }
            | Self::NoReceiver { .. }
            | Self::StartsAgain => Severity::Warning,
            Self::Between { .. }
            | Self::CannotFail { .. }
            | Self::GoalOffGraph { .. }
            | Self::SaveRestarts
            | Self::SaveForgets
            | Self::OwnStreamNotVerified => Severity::Note,
        }
    }

    /// The code and what fills the places of a translated text.
    pub fn parts(&self) -> (&'static str, Vec<(&'static str, String)>) {
        let one = |k, v: &str| vec![(k, v.to_owned())];
        match self {
            Self::DoesNotStart => ("does-not-start", vec![]),
            Self::GoalUnreachable { goal } => ("goal-unreachable", one("goal", &goal.to_string())),
            Self::NoCompletion => ("no-completion", vec![]),
            Self::NotRemembered => ("not-remembered", vec![]),
            Self::NoMarker { goal } => ("no-marker", one("goal", &goal.to_string())),
            Self::GoalOffGraph { goal, reach } => (
                "goal-off-graph",
                vec![("goal", goal.to_string()), ("why", reach.text())],
            ),
            Self::NoWay { object, reach } => (
                "no-way",
                vec![("object", object.clone()), ("why", reach.text())],
            ),
            Self::NotPlaced { class, object } => (
                "not-placed",
                vec![("class", class.clone()), ("object", object.clone())],
            ),
            Self::NoText { what, tables } => (
                "no-text",
                vec![("what", what.clone()), ("tables", tables.clone())],
            ),
            Self::NumberTaken { number, by } => (
                "number-taken",
                vec![("number", number.to_string()), ("by", by.clone())],
            ),
            Self::Between {
                number,
                after,
                before,
            } => (
                "between",
                vec![
                    ("number", number.to_string()),
                    ("after", after.clone()),
                    ("before", before.clone()),
                ],
            ),
            Self::CheckpointOutsideRoot { stream } => {
                ("checkpoint-outside-root", one("stream", stream))
            }
            Self::LoadReplacesStory => ("load-replaces-story", vec![]),
            Self::NoReceiver { message } => ("no-receiver", one("message", message)),
            Self::NeverSent { message } => ("never-sent", one("message", message)),
            Self::CannotFail { checkpoint: true } => ("cannot-fail-story", vec![]),
            Self::CannotFail { checkpoint: false } => ("cannot-fail", vec![]),
            Self::FailureStuck { by } => ("failure-stuck", one("by", by)),
            Self::StartsAgain => ("starts-again", vec![]),
            Self::NoObject { guid, what } => (
                "no-object",
                vec![("guid", guid.clone()), ("what", what.clone())],
            ),
            Self::NoDialogue { name } => ("no-dialogue", one("name", name)),
            Self::SaveRestarts => ("save-restarts", vec![]),
            Self::SaveStuck => ("save-stuck", vec![]),
            Self::SaveForgets => ("save-forgets", vec![]),
            Self::OwnStreamNotVerified => ("own-stream-not-verified", vec![]),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::DoesNotStart => {
                "the start does not bring the first goal to the screen: look at the messages from the start to `ready` in the logic graph".into()
            }
            Self::GoalUnreachable { goal } => format!(
                "goal {goal} cannot be done: nothing the player does moves the mission on from it"
            ),
            Self::NoCompletion => "the goals are done, but the mission does not end".into(),
            Self::NotRemembered => {
                "the end does not set the variable of the mission: saves will not know it is done".into()
            }
            Self::NoMarker { goal } => format!("goal {goal} has no marker on the map"),
            Self::GoalOffGraph { goal, reach } => format!(
                "no character walks to the marker of goal {goal}: {}; the player gets there if he can climb, jump or drive",
                reach.text()
            ),
            Self::NoWay { object, reach } => {
                format!(
                    "the character of {object} does not get to where he is sent: {}",
                    reach.text()
                )
            }
            Self::NotPlaced { class, object } => {
                format!("{class} {object} stands at the origin of the level: give it a position")
            }
            Self::NoText { what, tables } => {
                format!("the text of {what} is not in {tables}: the game would show nothing")
            }
            Self::NumberTaken { number, by } => {
                format!("the checkpoint number {number} is also that of `{by}`: a save would continue there")
            }
            Self::Between {
                number,
                after,
                before,
            } => format!(
                "checkpoint {number} stands in the story after {after} and before {before}: while it is current, the game takes the story to be there"
            ),
            Self::CheckpointOutsideRoot { stream } => format!(
                "the checkpoint is in {stream}, not in the root stream of the city: a save may not find it"
            ),
            Self::LoadReplacesStory => {
                "the mission starts by itself after the level loads and becomes the current checkpoint, whatever the story is at: start it by a message of the story, or leave the checkpoint out".into()
            }
            Self::NoReceiver {message} => format!("No receiver for {message} in the checked groups. Check the target or its stream."),
            Self::NeverSent { message } => format!(
                "no object of the game or of the workspace sends `{message}`: the mission waits for it (a script or a module may send it)"
            ),
            Self::CannotFail { checkpoint: true } => {
                "nothing fails the mission; the death of the player starts it again (read in the code of the game, not tried)".into()
            }
            Self::CannotFail { checkpoint: false } => {
                "nothing fails the mission; it goes on after the death of the player (read in the code of the game, not tried)".into()
            }
            Self::FailureStuck { by } => {
                format!("after the failure ({by}) the mission does not come back")
            }
            Self::StartsAgain => {
                "once done, the mission starts again after a death, a loaded save or a new visit to the level".into()
            }
            Self::NoObject { guid, what } => {
                format!("{what} {guid} is no object of the game")
            }
            Self::NoDialogue { name } => format!("there is no dialogue `{name}` in the game"),
            Self::SaveRestarts => {
                "a save made during the mission starts it from the first goal; goals already done are not kept".into()
            }
            Self::SaveStuck => {
                "a save made during the mission does not bring the first goal back: `restarted` must lead to `ready`".into()
            }
            Self::SaveForgets => {
                "a save does not keep a mission beside the story: after loading it waits for its start again; once done, it stays done (the saved variable)".into()
            }
            Self::OwnStreamNotVerified => {
                "the checkpoint is in the level and the rest in a stream of its own; a save loaded before that stream was not tried".into()
            }
        }
    }
}

/// A finding with its text.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub severity: Severity,
    #[serde(flatten)]
    pub kind: Kind,
    pub text: String,
}

impl From<Kind> for Finding {
    fn from(kind: Kind) -> Self {
        Self {
            severity: kind.severity(),
            text: kind.text(),
            kind,
        }
    }
}

/// A goal as the check saw it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoalReport {
    /// From 1.
    pub number: usize,
    /// Its text, in the first language that has it.
    pub text: String,
    /// What did it in the dry run: `enter:<box>` or `send:<message>`.
    pub done_by: Option<String>,
    pub marker: Option<[f32; 3]>,
}

/// The mission and what was found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub id: String,
    pub title: String,
    /// Where its objects are: SimGroup and how many.
    pub groups: Vec<(String, usize)>,
    /// The scope of the logic graph that shows them.
    pub scope: Option<String>,
    pub checkpoint: Option<i32>,
    pub goals: Vec<GoalReport>,
    /// The worst first.
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn errors(&self) -> impl Iterator<Item = &Finding> {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
    }

    pub fn ok(&self) -> bool {
        self.errors().next().is_none()
    }
}

/// A mission found by [`missions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub id: String,
    pub title: String,
    /// `gf2/queens#6` or the key of a SimGroup of the workspace.
    pub group: String,
}

/// A checkpoint of the game or of the workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckpointInfo {
    pub number: i32,
    pub title: String,
    pub stream: String,
    pub guid: String,
}

/// A SimGroup with where it is, for the messages.
struct Group {
    label: String,
    stream: String,
    group: SimGroup,
}

const CLASS_CHECKPOINT: u32 = 0xdc24_db08;
/// The streams with the checkpoints of the game (docs/analysis/story.md §4).
const ROOTS: [&str; 3] = ["gf2/queens", "gf2/miami", "gf2/cuba"];
const GLOBALS: &str = "gf2/globals_global";

/// The SimGroups a mission can be in: those the workspace changes or adds,
/// and those of the root streams.
fn groups(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
) -> Result<Vec<Group>> {
    let mut out: Vec<Group> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let roots: Vec<usize> = ROOTS.iter().filter_map(|r| game.find_stream(r)).collect();
    let mut wanted = roots;
    // A level of a small game has no city root; its changed streams are here.
    if let Some(ws) = ws {
        for change in ws.changes().filter(|c| c.key.type_id == TYPE_SIMGROUP) {
            let Some(data) = ws.data(&change.key)? else {
                continue;
            };
            let stream = change.key.stream.clone();
            let place = game.find_stream(&stream).and_then(|s| {
                let r = change.key.find_in(game.open_stream(s).ok()?.layout())?;
                Some(format!("{stream}#{r}"))
            });
            seen.insert(change.key.to_string());
            out.push(Group {
                label: place.unwrap_or_else(|| change.key.to_string()),
                stream,
                group: SimGroup::parse(&data)?,
            });
        }
    }
    wanted.dedup();
    for e in &index.entries {
        let stream = e.stream as usize;
        if e.header.type_id != TYPE_SIMGROUP || !wanted.contains(&stream) {
            continue;
        }
        let name = game.streams()[stream].stream_name();
        let key = crate::workspace::ResourceKey::new(&name, &e.header);
        if !seen.insert(key.to_string()) {
            continue;
        }
        let data = game
            .open_stream(stream)?
            .resource_data(e.resource as usize)?;
        out.push(Group {
            label: format!("{name}#{}", e.resource),
            stream: name,
            group: SimGroup::parse(&data)?,
        });
    }
    Ok(out)
}

/// The checkpoints of the cities, as the workspace has them.
pub fn checkpoints(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
) -> Result<Vec<CheckpointInfo>> {
    Ok(checkpoints_of(&groups(game, index, Some(ws))?))
}

fn checkpoints_of(groups: &[Group]) -> Vec<CheckpointInfo> {
    let mut out = Vec::new();
    for g in groups {
        for o in &g.group.objects {
            if o.class != CLASS_CHECKPOINT {
                continue;
            }
            let Some(Value::Int(number)) = g.group.attr(o, CLASS_CHECKPOINT, 1) else {
                continue;
            };
            out.push(CheckpointInfo {
                number: *number,
                title: string(&g.group, o, CLASS_CHECKPOINT, 0).unwrap_or_default(),
                stream: g.stream.clone(),
                guid: o.guid.to_string(),
            });
        }
    }
    out.sort_by_key(|c| c.number);
    out
}

fn string(
    g: &SimGroup,
    o: &crate::resource::simgroup::Object,
    class: u32,
    index: u16,
) -> Option<String> {
    match g.attr(o, class, index) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// The missions made here: a `<id>_reached` message that sets the variable
/// `<id>_done`.
pub fn missions(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
) -> Result<Vec<Found>> {
    let class = string_id("VariableOperator");
    let mut out: Vec<Found> = Vec::new();
    let groups = groups(game, index, ws)?;
    let names = variable_names(game, index, ws)?;
    for g in &groups {
        for o in &g.group.objects {
            if o.class != class {
                continue;
            }
            let Some(id) = string(&g.group, o, class, 0)
                .and_then(|m| m.strip_suffix("_reached").map(str::to_owned))
            else {
                continue;
            };
            let sets = match g.group.attr(o, class, 2) {
                Some(Value::Hash(h)) => names.get(&h.0),
                _ => None,
            };
            if sets.is_none_or(|n| !n.eq_ignore_ascii_case(&format!("{id}_done")))
                || out.iter().any(|f| f.id == id)
            {
                continue;
            }
            let title = groups
                .iter()
                .find_map(|g| title_of(&g.group, &id))
                .unwrap_or_default();
            out.push(Found {
                id,
                title,
                group: g.label.clone(),
            });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

fn title_of(group: &SimGroup, id: &str) -> Option<String> {
    let start = format!("{id}_start");
    group
        .objects
        .iter()
        .filter(|o| o.class == CLASS_CHECKPOINT)
        .find(|o| {
            string(group, o, CLASS_CHECKPOINT, 7).is_some_and(|m| m.eq_ignore_ascii_case(&start))
        })
        .and_then(|o| string(group, o, CLASS_CHECKPOINT, 0))
}

/// Entry hash → name of the variables of the dictionaries.
fn variable_names(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
) -> Result<HashMap<u32, String>> {
    let mut out = HashMap::new();
    for e in &index.entries {
        if e.header.type_id != TYPE_VARIABLE_DICTIONARY {
            continue;
        }
        let data = data(game, ws, e.stream as usize, e.resource as usize)?;
        for v in VariableDictionary::parse(&data)?.variables {
            out.insert(v.hash.0, v.name);
        }
    }
    Ok(out)
}

fn data(
    game: &GameInstance,
    ws: Option<&Workspace>,
    stream: usize,
    resource: usize,
) -> Result<Vec<u8>> {
    match ws {
        Some(ws) => ws.current_data(game, stream, resource),
        None => game.open_stream(stream)?.resource_data(resource),
    }
}

/// The objects of the mission alone, as one group for each SimGroup.
struct Objects {
    groups: Vec<Group>,
    /// Messages from outside the mission that its objects wait for.
    outside: Vec<String>,
}

/// The pins of an object: whether it is an output, and the message.
fn pins(g: &SimGroup, o: &crate::resource::simgroup::Object) -> Vec<(bool, String)> {
    LogicSchema::gf2()
        .object_pins(g, o)
        .into_iter()
        .filter_map(|p| match (&p.attr.pin, p.value) {
            (PinKind::In, Some(Value::String(m))) if !m.is_empty() => Some((false, m)),
            (PinKind::Out, Some(Value::String(m))) if !m.is_empty() => Some((true, m)),
            _ => None,
        })
        .collect()
}

fn objects_of(all: &[Group], id: &str) -> Result<Objects> {
    let prefix = format!("{}_", id.to_ascii_lowercase());
    let own = |m: &str| m.to_ascii_lowercase().starts_with(&prefix);
    let mut groups = Vec::new();
    let mut heard = BTreeSet::new();
    let mut sent = BTreeSet::new();
    for g in all {
        let mut picked = SimGroup::empty();
        for (n, o) in g.group.objects.iter().enumerate() {
            let pins = pins(&g.group, o);
            if !pins.iter().any(|(_, m)| own(m)) {
                continue;
            }
            for (out, m) in &pins {
                if *out {
                    sent.insert(string_id(m));
                } else {
                    heard.insert(m.clone());
                }
            }
            picked.copy_object_from(&g.group, n, o.guid)?;
        }
        if !picked.objects.is_empty() {
            groups.push(Group {
                label: g.label.clone(),
                stream: g.stream.clone(),
                group: picked,
            });
        }
    }
    Ok(Objects {
        groups,
        outside: heard
            .into_iter()
            .filter(|m| !sent.contains(&string_id(m)) && m != RESPAWNED)
            .collect(),
    })
}

impl Objects {
    fn is_rescue(&self, id: &str) -> bool {
        let trigger = format!("{id}_trydoor");
        self.groups.iter().any(|g| {
            g.group.objects.iter().any(|o| {
                o.class == string_id("MultiManager")
                    && string(&g.group, o, o.class, 0)
                        .is_some_and(|s| s.eq_ignore_ascii_case(&trigger))
            })
        })
    }
}

/// A dry run of the mission.
struct Play<'a> {
    run: Run,
    objects: &'a Objects,
    /// Show and hide message of every goal, in the order of the goals.
    goals: &'a [(String, String)],
    id: &'a str,
}

/// Longest wait after something happens: the relays of a mission wait up to
/// ten seconds.
const WAIT: f64 = 12.0;

impl<'a> Play<'a> {
    fn new(
        objects: &'a Objects,
        goals: &'a [(String, String)],
        id: &'a str,
        entries: &HashMap<u32, String>,
        done: bool,
        timers: bool,
    ) -> Result<Self> {
        let mut groups = Vec::new();
        for (n, g) in objects.groups.iter().enumerate() {
            let mut group = SimGroup::parse(&g.group.encode())?;
            if !timers {
                for k in (0..group.objects.len()).rev() {
                    if is_failure_timer(&group, &group.objects[k], id) {
                        group.remove_object(k)?;
                    }
                }
            }
            groups.push(LoadedGroup {
                location: Location {
                    stream: n,
                    resource: 0,
                },
                stream: g.stream.clone(),
                group,
            });
        }
        let mut variables: Vec<_> = entries
            .values()
            .filter(|n| {
                n.to_ascii_lowercase()
                    .starts_with(&format!("{}_", id.to_ascii_lowercase()))
            })
            .map(|n| {
                let is_done = n.eq_ignore_ascii_case(&format!("{id}_done"));
                (n.clone(), i32::from(done && is_done))
            })
            .collect();
        let mut reactions = Vec::new();
        for g in &groups {
            for o in &g.group.objects {
                let get = |i| string(&g.group, o, o.class, i);
                let mut react = |on: Option<String>, send: Vec<(Option<String>, f64)>| {
                    reactions.push(ManualReaction {
                        object: o.guid.to_string(),
                        on,
                        send: send
                            .into_iter()
                            .filter_map(|(m, delay)| Some(ManualOut { message: m?, delay }))
                            .collect(),
                    });
                };
                match o.class_name() {
                    // A standalone check rehearses a chained job after
                    // the prerequisite was completed. Do not invent a
                    // variable if its dictionary reference is broken.
                    Some("VariableSwitch")
                        if get(0).as_deref() == Some(&format!("{id}_unlock"))
                            && get(6).as_deref() == Some(&format!("{id}_offer"))
                            && let Some(Value::Hash(key)) = g.group.attr(o, o.class, 1)
                            && let Some(name) = entries.get(&key.0)
                            && name.ends_with("_done")
                            && name != &format!("{id}_done") =>
                    {
                        variables.push((name.clone(), 1));
                    }
                    // The venue changes hands when the engine says so.
                    Some("TestBuildingOwnership")
                        if get(2)
                            .is_some_and(|m| message::engine_name(string_id(&m)).is_some()) =>
                    {
                        react(get(2), vec![(get(3), 0.0)]);
                    }
                    _ => {}
                }
            }
        }
        let mut run = Run::new(
            RunInput {
                groups,
                chunks: HashMap::new(),
                variables,
                entries: entries.iter().map(|(h, n)| (*h, string_id(n))).collect(),
                around: Vec::new(),
            },
            RunOptions {
                lua: false,
                ..RunOptions::default()
            },
        );
        for r in &reactions {
            run.add_reaction(r);
        }
        Ok(Self {
            run,
            objects,
            goals,
            id,
        })
    }

    /// Gives an input now and lets `seconds` pass.
    fn give(&mut self, input: Input, seconds: f64) {
        let now = self.run.time();
        self.run.schedule(now, input);
        self.run.run(Until::Time(now + seconds), 20_000);
    }

    fn wait(&mut self, seconds: f64) {
        let until = self.run.time() + seconds;
        self.run.run(Until::Time(until), 20_000);
    }

    /// Where in the journal a message was first sent, from entry `from` on.
    fn sent_at(&self, message: &str, from: usize) -> Option<usize> {
        let hash = format!("{:08x}", string_id(message));
        (from..self.run.journal().len()).find(
            |&n| matches!(&self.run.journal()[n].what, What::Send { hash: h, .. } if *h == hash),
        )
    }

    fn was_sent(&self, message: &str) -> bool {
        self.sent_at(message, 0).is_some()
    }

    /// The current checkpoint starts again: after a failure, a death or a
    /// loaded save (docs/analysis/story.md §3.5). The engine empties the
    /// queue of delayed messages before the player is back.
    fn restart(&mut self) {
        self.give(Input::Message(format!("{}_restarted", self.id)), 0.0);
        self.run.forget_delayed();
        self.give(Input::Message(RESPAWNED.into()), WAIT);
    }

    /// Whether the mission failed and its first goal appeared again, by
    /// itself or when the player started it again.
    fn comes_back(&mut self, failing: &[String]) -> bool {
        let Some(failed) = self.sent_at(&format!("{}_fail", self.id), 0) else {
            return false;
        };
        let restarts = self.objects.groups.iter().any(|g| {
            g.group.objects.iter().any(|o| {
                o.class_name() == Some("CheckpointFailure")
                    && string(&g.group, o, o.class, 3).is_some_and(|m| self.was_sent(&m))
            })
        });
        if restarts {
            self.restart();
        }
        let first = self.goals[0].0.clone();
        let alone = |run: &Self| run.shown().iter().all(|&n| n == 0);
        if self.sent_at(&first, failed).is_none() {
            for (input, _) in self.moves(failing) {
                self.give(input, WAIT);
                // Stop when entry succeeds. Injecting the remaining
                // signals (e.g. ownership changed) can itself complete
                // the first objective and report a false restart failure.
                if self.sent_at(&first, failed).is_some() {
                    break;
                }
            }
        }
        self.sent_at(&first, failed).is_some() && alone(self)
    }

    /// The goals on the screen now, from 0.
    fn shown(&self) -> Vec<usize> {
        let mut on = vec![false; self.goals.len()];
        let hashes: Vec<(String, String)> = self
            .goals
            .iter()
            .map(|(s, h)| {
                (
                    format!("{:08x}", string_id(s)),
                    format!("{:08x}", string_id(h)),
                )
            })
            .collect();
        for e in self.run.journal() {
            if let What::Send { hash, .. } = &e.what {
                for (n, (show, hide)) in hashes.iter().enumerate() {
                    if hash == show {
                        on[n] = true;
                    } else if hash == hide {
                        on[n] = false;
                    }
                }
            }
        }
        (0..on.len()).filter(|&n| on[n]).collect()
    }

    /// The boxes that are switched on.
    fn boxes(&self) -> Vec<usize> {
        self.run
            .actors()
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                matches!(
                    &a.model,
                    Model::Trigger {
                        switch: Switch::On,
                        ..
                    }
                )
            })
            .map(|(n, _)| n)
            .collect()
    }

    /// Physical events have no generic simulator. Only acknowledge the
    /// recorded door's unlock and a request wired to the actual SpawnPoint.
    fn rescue_events(&mut self) {
        let name = |suffix: &str| format!("{}_{}", self.id, suffix);
        let opened = name("opened");
        let spawned = name("host_spawned");
        if !self.was_sent(&name("trydoor")) || self.was_sent(&spawned) {
            return;
        }
        let door = self.objects.groups.iter().any(|g| {
            g.group.objects.iter().any(|o| {
                o.class == string_id("Door")
                    && g.group.model(o).is_some()
                    && string(&g.group, o, o.class, 18) == Some(opened.clone())
                    && string(&g.group, o, o.class, 15).is_some_and(|m| self.was_sent(&m))
            })
        });
        if door && !self.was_sent(&opened) {
            self.give(Input::Message(opened), WAIT);
        }
        let present = self.objects.groups.iter().any(|g| {
            g.group.objects.iter().any(|o| {
                if o.class != string_id("SpawnPoint")
                    || string(&g.group, o, o.class, 6) != Some(spawned.clone())
                {
                    return false;
                }
                let Some(Value::Guid(requester)) = g.group.attr(o, o.class, 0) else {
                    return false;
                };
                g.group.objects.iter().any(|r| {
                    r.guid == *requester
                        && r.class == string_id("SpecificNpcRequester")
                        && matches!(g.group.attr(r, r.class, 1), Some(Value::Guid(_)))
                        && string(&g.group, r, r.class, 0).is_some_and(|m| self.was_sent(&m))
                })
            })
        });
        if present {
            self.give(Input::Message(spawned), WAIT);
        }
    }

    /// Enter an active box or send a possible external signal.
    fn moves(&self, failing: &[String]) -> Vec<(Input, String)> {
        let mut out: Vec<(Input, String)> = self
            .boxes()
            .into_iter()
            .map(|n| {
                (
                    Input::Enter(format!("#{n}")),
                    format!("enter:{}", self.run.actors()[n].guid),
                )
            })
            .collect();
        for m in &self.objects.outside {
            if !failing.contains(m)
                && !(self.objects.is_rescue(self.id)
                    && [
                        "opened",
                        "host_spawned",
                        "present",
                        "request",
                        "trydoor",
                        "release",
                        "exit",
                    ]
                    .iter()
                    .any(|s| m.eq_ignore_ascii_case(&format!("{}_{}", self.id, s))))
            {
                out.push((Input::Message(m.clone()), format!("send:{m}")));
            }
        }
        out
    }

    /// Loads the level and starts the mission; whether the first goal came.
    fn begin(&mut self, failing: &[String], load: f64) -> bool {
        self.give(Input::Load, load);
        if self.shown().contains(&0) {
            return true;
        }
        for (input, _) in self.moves(failing) {
            self.give(input, WAIT);
            if self.shown().contains(&0) {
                return true;
            }
        }
        false
    }

    /// Does the goals on the screen up to goal `until`; what did each. Stops
    /// at the first that cannot be done.
    fn play(
        &mut self,
        until: usize,
        failing: &[String],
        branches: &[(usize, String)],
        choices: usize,
    ) -> Vec<(usize, String)> {
        let mut by = Vec::new();
        let advanced =
            |p: &Self, goal| p.reached() || matches!(p.shown().as_slice(), [next] if *next > goal);
        for _ in 0..until {
            let shown = self.shown();
            let [goal] = shown.as_slice() else { break };
            let goal = *goal;
            if goal >= until {
                break;
            }
            let alternative = branches.iter().enumerate().find(|(_, (n, _))| *n == goal);
            if let Some((bit, (_, message))) = alternative
                && choices & (1 << bit) != 0
            {
                self.give(Input::Message(message.clone()), WAIT);
                if !advanced(self, goal) {
                    break;
                }
                by.push((goal, format!("send:{message}")));
                continue;
            }
            // A defence is completed by uninterrupted ownership, not a
            // message from outside. Drive the real timer, including its
            // cancellation and the ownership check.
            let check = format!("{}_check{}", self.id, goal + 1);
            let hold = self
                .run
                .actors()
                .iter()
                .find_map(|actor| match &actor.model {
                    Model::TestOwnership {
                        test: Some(test),
                        building,
                        family,
                        on_change: true,
                        ..
                    } if test.name.eq_ignore_ascii_case(&check) => Some((*building, *family)),
                    _ => None,
                });
            if let Some((venue, family)) = hold {
                let mut elapsed = 0.0;
                if self.shown().contains(&goal) {
                    self.give(Input::Owner(venue, format!("{family:08x}")), 0.0);
                    let Some(duration) =
                        self.run
                            .actors()
                            .iter()
                            .find_map(|actor| match &actor.model {
                                Model::MissionTimer {
                                    start: Some(start),
                                    duration,
                                    ..
                                } if start.name.eq_ignore_ascii_case(&format!(
                                    "{}_hold{}",
                                    self.id,
                                    goal + 1
                                )) =>
                                {
                                    Some(*duration)
                                }
                                _ => None,
                            })
                    else {
                        break;
                    };
                    elapsed = duration;
                    self.wait(duration + 0.6);
                }
                if !advanced(self, goal) {
                    break;
                }
                by.push((goal, format!("owner:{venue}={family:08x};wait:{elapsed}")));
                continue;
            }
            let mut done = None;
            for (input, text) in self.moves(failing) {
                if let Some((_, (_, alternate))) = alternative
                    && matches!(&input, Input::Message(m) if m.eq_ignore_ascii_case(alternate))
                {
                    continue;
                }
                self.give(input, WAIT);
                if goal == 0 {
                    self.rescue_events();
                }
                if advanced(self, goal) {
                    done = Some(text);
                    break;
                }
            }
            match done {
                Some(text) => by.push((goal, text)),
                None => break,
            }
        }
        by
    }

    fn reached(&self) -> bool {
        self.was_sent(&format!("{}_reached", self.id))
    }
}

/// How long loading the level may take to start the mission by itself.
fn load_time(objects: &Objects) -> f64 {
    let class = string_id("TriggerAuto");
    let mut longest = 0.0f64;
    for g in &objects.groups {
        for o in g.group.objects.iter().filter(|o| o.class == class) {
            if let Some(Value::Float(d)) = g.group.attr(o, class, 1) {
                longest = longest.max(f64::from(*d));
            }
        }
    }
    longest + WAIT
}

/// Messages from outside that only fail the mission.
fn failing(objects: &Objects, id: &str) -> Vec<String> {
    let fail = format!("{id}_fail");
    let class = string_id("VariableSwitch");
    let mut out = Vec::new();
    for g in &objects.groups {
        for o in &g.group.objects {
            let pins = pins(&g.group, o);
            let sends_fail = pins
                .iter()
                .any(|(out, m)| *out && m.eq_ignore_ascii_case(&fail));
            if o.class == class && sends_fail {
                out.extend(pins.into_iter().filter(|(o, _)| !o).map(|(_, m)| m));
            }
        }
    }
    // Wired straight to the failure.
    for g in &objects.groups {
        for o in &g.group.objects {
            if o.class_name() == Some("CheckpointFailure")
                && let Some(m) = string(&g.group, o, o.class, 3)
                && objects.outside.contains(&m)
            {
                out.push(m);
            }
        }
    }
    out
}

/// Checks the mission `id` as the workspace has it. Only reads.
pub fn check(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    id: &str,
) -> Result<Report> {
    let all = groups(game, index, ws)?;
    let objects = objects_of(&all, id)?;
    let objective = string_id("UIHudObjective");
    let is_goal = |g: &Group| g.group.objects.iter().any(|o| o.class == objective);
    if !objects.groups.iter().any(is_goal) {
        let known: Vec<String> = missions(game, index, ws)?
            .into_iter()
            .map(|m| m.id)
            .collect();
        return Err(bad(format!(
            "no mission `{id}` in the workspace: no UIHudObjective hears a message `{id}_…`{}",
            if known.is_empty() {
                String::new()
            } else {
                format!("; there are: {}", known.join(", "))
            }
        )));
    }
    let mut found: Vec<Kind> = Vec::new();
    let entries = variable_names(game, index, ws)?;
    let texts = Texts::read(game, index, ws)?;

    // Goals in the order of their messages: ready, goal2, goal3…
    let mut goals: Vec<(usize, String, String, Option<u32>)> = Vec::new();
    for g in &objects.groups {
        for o in g.group.objects.iter().filter(|o| o.class == objective) {
            let show = string(&g.group, o, objective, 0).unwrap_or_default();
            let hide = string(&g.group, o, objective, 1).unwrap_or_default();
            let text = match g.group.attr(o, objective, 3) {
                Some(Value::Hash(h)) => Some(h.0),
                _ => None,
            };
            let order = show
                .to_ascii_lowercase()
                .rsplit_once("_goal")
                .and_then(|(_, n)| n.parse().ok())
                .unwrap_or(1);
            goals.push((order, show, hide, text));
        }
    }
    goals.sort_by_key(|g| g.0);
    let pairs: Vec<(String, String)> = goals
        .iter()
        .map(|(_, s, h, _)| (s.clone(), h.clone()))
        .collect();

    // The checkpoint.
    let checkpoint = all.iter().find_map(|g| {
        let start = format!("{id}_start");
        let o = g.group.objects.iter().find(|o| {
            o.class == CLASS_CHECKPOINT
                && string(&g.group, o, CLASS_CHECKPOINT, 7)
                    .is_some_and(|m| m.eq_ignore_ascii_case(&start))
        })?;
        match g.group.attr(o, CLASS_CHECKPOINT, 1) {
            Some(Value::Int(n)) => Some((*n, o.guid.to_string(), g.stream.clone())),
            _ => None,
        }
    });
    if let Some((number, guid, stream)) = &checkpoint {
        check_checkpoint(&all, *number, guid, stream, &mut found);
        if objects.groups.iter().any(|g| g.stream != *stream) {
            found.push(Kind::OwnStreamNotVerified);
        }
    }

    // Markers, boxes, texts, rewards.
    let markers = check_objects(game, index, ws, &objects, &all, &texts, &mut found)?;
    for (n, (_, show, _, _)) in goals.iter().enumerate() {
        if !markers.iter().any(|(s, _)| s.eq_ignore_ascii_case(show)) {
            found.push(Kind::NoMarker { goal: n + 1 });
        }
    }
    let on_map: Vec<(usize, [f32; 3])> = goals
        .iter()
        .enumerate()
        .filter_map(|(n, (_, show, _, _))| {
            let (_, at) = markers.iter().find(|(s, _)| s.eq_ignore_ascii_case(show))?;
            Some((n + 1, *at))
        })
        .collect();
    let streams: BTreeSet<&str> = objects.groups.iter().map(|g| g.stream.as_str()).collect();
    check_ways(game, index, ws, &on_map, &streams, &mut found)?;
    for m in &objects.outside {
        if !is_sent(&all, m) {
            found.push(Kind::NeverSent { message: m.clone() });
        }
    }

    // The game: start, goals, end.
    let failing = failing(&objects, id);
    let load = load_time(&objects);
    let play = |done, timers| Play::new(&objects, &pairs, id, &entries, done, timers);
    // Recover alternate switches from the *recorded* SimGroups. Exercise
    // both choices, including joins, without needing the original JSON.
    let mut branches = Vec::new();
    for goal in 0..pairs.len().min(super::MAX_GOALS) {
        let alt = format!("{id}_alt{}", goal + 1);
        if let Some(message) = objects.groups.iter().find_map(|g| {
            g.group.objects.iter().find_map(|o| {
                if o.class != string_id("VariableSwitch")
                    || !string(&g.group, o, o.class, 6)
                        .is_some_and(|s| s.eq_ignore_ascii_case(&alt))
                {
                    return None;
                }
                string(&g.group, o, o.class, 0)
            })
        }) {
            branches.push((goal, message));
        }
    }
    let mut done_by = vec![None; pairs.len()];
    for choices in 0..(1 << branches.len()) {
        let mut game_run = play(false, false)?;
        if !game_run.begin(&failing, load) {
            found.push(Kind::DoesNotStart);
            break;
        }
        for (n, action) in game_run.play(pairs.len(), &failing, &branches, choices) {
            done_by[n].get_or_insert(action);
        }
        if !game_run.reached() {
            found.push(Kind::NoCompletion);
            continue;
        }
        let done = format!("{id}_done");
        let set = game_run
            .run
            .variables()
            .iter()
            .any(|(n, v, _)| n.eq_ignore_ascii_case(&done) && *v != 0);
        if !set {
            found.push(Kind::NotRemembered);
        }
    }
    if !found.contains(&Kind::DoesNotStart) {
        for (n, action) in done_by.iter().enumerate() {
            if action.is_none() {
                found.push(Kind::GoalUnreachable { goal: n + 1 });
            }
        }
    }

    // The failure: at the first goal and at the last.
    let has_timer = objects.groups.iter().any(|g| {
        g.group
            .objects
            .iter()
            .any(|o| is_failure_timer(&g.group, o, id))
    });
    if !has_timer && failing.is_empty() {
        found.push(Kind::CannotFail {
            checkpoint: checkpoint.is_some(),
        });
    }
    if done_by.iter().all(Option::is_some) {
        let mut ways: Vec<Option<String>> = failing.iter().cloned().map(Some).collect();
        if has_timer {
            ways.push(None);
        }
        for way in ways {
            let mut stuck = false;
            for goal in BTreeSet::from([0, pairs.len() - 1]) {
                let mut run = play(false, way.is_none())?;
                run.begin(&failing, load);
                match &way {
                    Some(m) => {
                        run.play(goal, &failing, &branches, 0);
                        run.give(Input::Message(m.clone()), WAIT);
                    }
                    // The time runs whatever the player does.
                    None => run.wait(timer_length(&objects) + WAIT),
                }
                if objects.is_rescue(id) {
                    // A specific requester is spent until the next level load.
                    // A hostage cannot die before the door opens.
                    if goal != 0 || way.as_deref() != Some(&format!("{id}_dead")) {
                        stuck |= !run.was_sent(&format!("{id}_fail"))
                            || run.reached()
                            || !run.shown().is_empty();
                    }
                } else {
                    stuck |= !run.comes_back(&failing);
                }
            }
            // The message may be the death of the player: the engine drops
            // what waits, whatever the mission has come to by then.
            if let (Some(m), None) = (&way, &checkpoint)
                && !objects.is_rescue(id)
            {
                for back in [0.05, 0.5, 3.0, 5.5, 6.5] {
                    let mut run = play(false, false)?;
                    run.begin(&failing, load);
                    run.give(Input::Message(m.clone()), back);
                    run.run.forget_delayed();
                    run.give(Input::Message(RESPAWNED.into()), WAIT);
                    stuck |= !run.comes_back(&failing);
                }
            }
            if stuck {
                found.push(Kind::FailureStuck {
                    by: way.unwrap_or_else(|| "timer".into()),
                });
            }
        }
    }

    // A loaded save, during the mission and after it.
    if checkpoint.is_some() {
        let mut run = play(false, false)?;
        run.give(Input::Load, 0.5);
        run.restart();
        found.push(if run.shown() == [0] {
            Kind::SaveRestarts
        } else {
            Kind::SaveStuck
        });
    } else {
        found.push(Kind::SaveForgets);
    }
    let mut after = play(true, false)?;
    let again = after.begin(&failing, load) || {
        checkpoint.is_some() && {
            after.restart();
            after.shown().contains(&0)
        }
    };
    if again && !matches!(found.last(), Some(Kind::SaveStuck)) {
        found.push(Kind::StartsAgain);
    }
    if checkpoint.is_some() && starts_by_load(&objects, id) {
        found.push(Kind::LoadReplacesStory);
    }

    let mut findings: Vec<Finding> = Vec::new();
    for kind in found {
        let finding = Finding::from(kind);
        if !findings.contains(&finding) {
            findings.push(finding);
        }
    }
    findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
    let title = all
        .iter()
        .find_map(|g| title_of(&g.group, id))
        .unwrap_or_else(|| id.to_owned());
    Ok(Report {
        id: id.to_owned(),
        title,
        scope: objects
            .groups
            .iter()
            .max_by_key(|g| g.group.objects.len())
            .map(|g| match g.label.contains('#') {
                true => format!("group:{}", g.label),
                // Only in the workspace: named by its stream.
                false => format!("stream:{}", g.stream),
            }),
        groups: objects
            .groups
            .iter()
            .map(|g| (g.label.clone(), g.group.objects.len()))
            .collect(),
        checkpoint: checkpoint.map(|c| c.0),
        goals: goals
            .iter()
            .enumerate()
            .map(|(n, (_, show, _, text))| GoalReport {
                number: n + 1,
                text: text.and_then(|h| texts.first(h)).unwrap_or_default(),
                done_by: done_by[n].clone(),
                marker: markers
                    .iter()
                    .find(|(s, _)| s.eq_ignore_ascii_case(show))
                    .map(|(_, p)| *p),
            })
            .collect(),
        findings,
    })
}

fn is_failure_timer(group: &SimGroup, o: &crate::resource::simgroup::Object, id: &str) -> bool {
    o.class == string_id("MissionTimer")
        && string(group, o, o.class, 7)
            .is_some_and(|sent| sent.eq_ignore_ascii_case(&format!("{id}_fail")))
}

fn timer_length(objects: &Objects) -> f64 {
    let class = string_id("MissionTimer");
    let mut longest = 0.0f64;
    for g in &objects.groups {
        for o in g.group.objects.iter().filter(|o| o.class == class) {
            if let Some(Value::Float(d)) = g.group.attr(o, class, 3) {
                longest = longest.max(f64::from(*d));
            }
        }
    }
    longest
}

/// Whether a `TriggerAuto` starts the mission (and does not only offer it
/// at a place).
fn starts_by_load(objects: &Objects, id: &str) -> bool {
    let place = format!("{id}_offered");
    let mut auto = false;
    for g in &objects.groups {
        for o in &g.group.objects {
            auto |= o.class_name() == Some("TriggerAuto");
            if string(&g.group, o, string_id("TriggerBase"), 1)
                .is_some_and(|m| m.eq_ignore_ascii_case(&place))
            {
                return false;
            }
        }
    }
    auto
}

fn check_checkpoint(all: &[Group], number: i32, guid: &str, stream: &str, found: &mut Vec<Kind>) {
    let others: Vec<CheckpointInfo> = checkpoints_of(all)
        .into_iter()
        .filter(|c| c.guid != guid)
        .collect();
    if let Some(same) = others.iter().find(|c| c.number == number) {
        found.push(Kind::NumberTaken {
            number,
            by: same.title.clone(),
        });
    }
    if !others.iter().any(|c| c.stream == stream) {
        found.push(Kind::CheckpointOutsideRoot {
            stream: stream.to_owned(),
        });
        return;
    }
    let here: Vec<&CheckpointInfo> = others.iter().filter(|c| c.stream == stream).collect();
    let name = |c: Option<&&CheckpointInfo>| {
        c.map_or_else(|| "—".to_owned(), |c| format!("{} ({})", c.number, c.title))
    };
    found.push(Kind::Between {
        number,
        after: name(here.iter().rev().find(|c| c.number < number)),
        before: name(here.iter().find(|c| c.number > number)),
    });
}

/// The string tables of the languages.
struct Texts {
    tables: Vec<(String, StringTable)>,
}

impl Texts {
    fn read(game: &GameInstance, index: &ResourceIndex, ws: Option<&Workspace>) -> Result<Self> {
        let mut tables = Vec::new();
        for t in text::language_tables(game, index)? {
            let table = StringTable::parse(&data(game, ws, t.stream, t.resource)?)?;
            let name = t
                .language
                .unwrap_or_else(|| game.streams()[t.stream].stream_name());
            tables.push((name, table));
        }
        Ok(Self { tables })
    }

    /// The languages without the string.
    fn missing(&self, hash: u32) -> Vec<&str> {
        self.tables
            .iter()
            .filter(|(_, t)| t.find(hash).is_none())
            .map(|(n, _)| n.as_str())
            .collect()
    }

    fn first(&self, hash: u32) -> Option<String> {
        self.tables.iter().find_map(|(_, t)| {
            let at = t.find(hash)?;
            t.strings.first()?.get(at).cloned()
        })
    }
}

/// The texts of some strings, in the first language of the game that has
/// them.
pub fn texts(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    ids: &[u32],
) -> Result<HashMap<u32, String>> {
    let tables = Texts::read(game, index, ws)?;
    Ok(ids
        .iter()
        .filter_map(|id| Some((*id, tables.first(*id)?)))
        .collect())
}

/// Markers by the message that shows them.
fn check_objects(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    objects: &Objects,
    all: &[Group],
    texts: &Texts,
    found: &mut Vec<Kind>,
) -> Result<Vec<(String, [f32; 3])>> {
    let mut markers = Vec::new();
    let mut items: Vec<Guid> = Vec::new();
    for g in &objects.groups {
        for o in &g.group.objects {
            let class = o.class_name().unwrap_or_default().to_owned();
            let hash = |i| match g.group.attr(o, o.class, i) {
                Some(Value::Hash(h)) => Some(h.0),
                _ => None,
            };
            let text = match class.as_str() {
                "UIHudObjective" => Some(("the goal", hash(3))),
                "UIFanfare" => Some(("the line on the screen", hash(1))),
                "CheckpointFailure" => Some(("the failure", hash(1))),
                _ => None,
            };
            if let Some((what, hash)) = text {
                let missing = hash.map_or_else(|| vec!["any table"], |h| texts.missing(h));
                if !missing.is_empty() {
                    found.push(Kind::NoText {
                        what: format!("{what} ({class})"),
                        tables: missing.join(", "),
                    });
                }
            }
            if class == "UIHudMiniMapMarker" || class == "TriggerBox" {
                let at = g.group.transform(o).map(|m| [m[3][0], m[3][1], m[3][2]]);
                match at {
                    Some(p) if p != [0.0; 3] => {
                        if class == "UIHudMiniMapMarker"
                            && let Some(show) = string(&g.group, o, o.class, 9)
                        {
                            markers.push((show, p));
                        }
                    }
                    _ => found.push(Kind::NotPlaced {
                        class: class.clone(),
                        object: o.guid.to_string(),
                    }),
                }
            }
            if class == "GiveItemRelay"
                && let Some(Value::Guid(item)) = g.group.attr(o, o.class, 1)
            {
                items.push(*item);
            }
        }
    }
    let has = |g: &SimGroup, id: &Guid| g.objects.iter().any(|o| o.guid == *id);
    items.retain(|id| !all.iter().any(|g| has(&g.group, id)));
    if !items.is_empty()
        && let Some(stream) = game.find_stream(GLOBALS)
    {
        for e in &index.entries {
            if e.stream as usize == stream && e.header.type_id == TYPE_SIMGROUP {
                let group = SimGroup::parse(&data(game, ws, stream, e.resource as usize)?)?;
                items.retain(|id| !has(&group, id));
            }
        }
    }
    for id in items {
        found.push(Kind::NoObject {
            guid: id.to_string(),
            what: "the reward".into(),
        });
    }
    Ok(markers)
}

/// Whether something sends the message: the engine, an object of the game,
/// or an object the workspace changes or adds.
fn is_sent(all: &[Group], name: &str) -> bool {
    let hash = string_id(name);
    if message::engine_name(hash).is_some()
        || message::note(hash).is_some_and(|n| !n.sent_by.is_empty())
        || MessageCatalog::gf2()
            .get(hash)
            .is_some_and(|m| m.is_sent() || !m.mentions().is_empty())
    {
        return true;
    }
    all.iter().any(|g| {
        g.group.objects.iter().any(|o| {
            pins(&g.group, o)
                .iter()
                .any(|(out, m)| *out && string_id(m) == hash)
        })
    })
}

/// Whether people walk to the goals, and the characters of the mission's
/// streams to where they are sent.
fn check_ways(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    goals: &[(usize, [f32; 3])],
    streams: &BTreeSet<&str>,
    found: &mut Vec<Kind>,
) -> Result<()> {
    use crate::level::reach::check::{LevelPeople, level_of};
    let levels: BTreeSet<String> = streams.iter().map(|s| level_of(s)).collect();
    for level in &levels {
        let people = LevelPeople::load(game, index, ws, level)?;
        if people.nets.is_empty() {
            continue;
        }
        // The markers of a mission are in one level.
        if levels.len() == 1 {
            for (goal, at) in goals {
                if let Some(reach) = people.place(*at).reach {
                    found.push(Kind::GoalOffGraph { goal: *goal, reach });
                }
            }
        }
        for (object, reach) in people.lost_in(streams) {
            found.push(Kind::NoWay { object, reach });
        }
    }
    Ok(())
}

/// Looks over a description before the mission is made: whether the
/// characters, dialogues, weapons and messages it names are there.
pub fn check_spec(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    spec: &MissionSpec,
) -> Result<Vec<Finding>> {
    super::plan(spec)?;
    if let Some(rescue) = &spec.rescue {
        super::rescue::lookup(
            game,
            ws.ok_or_else(|| bad("a rescue needs a workspace with its building"))?,
            spec,
            rescue,
        )?;
    }
    let mut found = Vec::new();
    let mut signals: Vec<&Signal> = Vec::new();
    if let Start::Signal(signal) = &spec.start {
        signals.push(signal);
    }
    for goal in &spec.goals {
        if let GoalKind::Signal { signal, .. } = &goal.kind {
            signals.push(signal);
        }
    }
    if let Some(fail) = &spec.fail {
        signals.extend(&fail.signals);
    }
    let all = groups(game, index, ws)?;
    let own: Vec<String> = super::plan(spec)?.messages;
    for signal in &signals {
        if !is_sent(&all, &signal.message)
            && !own.iter().any(|m| m.eq_ignore_ascii_case(&signal.message))
        {
            found.push(Kind::NeverSent {
                message: signal.message.clone(),
            });
        }
        if let Some(name) = signal.dialogue.as_deref().map(str::trim)
            && !name.is_empty()
            && !has_dialogue(game, ws, name)
        {
            found.push(Kind::NoDialogue {
                name: name.to_owned(),
            });
        }
    }
    for message in spec.routes.iter().filter_map(|r| r.when.as_ref()) {
        if !is_sent(&all, message) {
            found.push(Kind::NeverSent {
                message: message.clone(),
            });
        }
    }
    let mut wanted: Vec<(Guid, &str)> = Vec::new();
    let mut unlinked: HashMap<u32, &String> = spec
        .goals
        .iter()
        .filter_map(|goal| goal.on_complete.as_ref())
        .map(|m| (string_id(m), m))
        .collect();
    if !unlinked.is_empty() {
        for g in &all {
            for object in &g.group.objects {
                for (out, name) in pins(&g.group, object) {
                    if !out {
                        unlinked.remove(&string_id(&name));
                    }
                }
            }
        }
        let mut names: Vec<_> = unlinked.into_values().collect();
        names.sort();
        found.extend(names.into_iter().map(|message| Kind::NoReceiver {
            message: message.clone(),
        }));
    }
    for wave in spec.goals.iter().flat_map(|goal| &goal.waves) {
        if let Some(call) = &wave.call
            && !is_sent(&all, call)
        {
            found.push(Kind::NeverSent {
                message: call.clone(),
            });
        }
        wanted.push((parse_guid(&wave.filter)?, "GenomeFilter"));
    }
    for npc in signals.iter().filter_map(|s| s.npc.as_deref()) {
        wanted.push((parse_guid(npc)?, "the character"));
    }
    for weapon in &spec.reward.weapons {
        wanted.push((parse_guid(weapon)?, "the weapon"));
    }
    let has = |g: &SimGroup, id: &Guid, what: &str| {
        g.objects.iter().any(|o| {
            o.guid == *id
                && (what != "GenomeFilter" || o.class_name() == Some("GenomeFilterEntity"))
        })
    };
    wanted.retain(|(id, what)| !all.iter().any(|g| has(&g.group, id, what)));
    if !wanted.is_empty() {
        for name in [GLOBALS, spec.level.trim()] {
            let Ok(scope) = ScopeSpec::parse(game, &format!("level:{name}")) else {
                continue;
            };
            let (loaded, _) = scope::load(game, ws, &scope::groups(game, index, &scope)?);
            wanted.retain(|(id, what)| !loaded.iter().any(|g| has(&g.group, id, what)));
        }
    }
    found.extend(wanted.into_iter().map(|(id, what)| Kind::NoObject {
        guid: id.to_string(),
        what: what.to_owned(),
    }));
    if let Some(cp) = &spec.checkpoint
        && let Some(same) = checkpoints_of(&all)
            .into_iter()
            .find(|c| c.number == cp.number)
    {
        found.push(Kind::NumberTaken {
            number: cp.number,
            by: same.title,
        });
    }
    if spec.checkpoint.is_some() && matches!(spec.start, Start::Load { .. }) {
        found.push(Kind::LoadReplacesStory);
    }
    for (n, goal) in spec.goals.iter().enumerate() {
        if goal.marker().is_none() {
            found.push(Kind::NoMarker { goal: n + 1 });
        }
    }
    let mut out: Vec<Finding> = found.into_iter().map(Finding::from).collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.severity));
    Ok(out)
}

/// A dialogue by the name of its stream or the hash alone.
fn has_dialogue(game: &GameInstance, ws: Option<&Workspace>, name: &str) -> bool {
    let name = crate::workspace::key::normalize_stream(name);
    let full = if name.contains('/') {
        name
    } else {
        format!("gf2/globalfolder/dlg/{name}")
    };
    game.find_stream(&full).is_some() || ws.is_some_and(|w| w.new_stream(&full).is_some())
}
