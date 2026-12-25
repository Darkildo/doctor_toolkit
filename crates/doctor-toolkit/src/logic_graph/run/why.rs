//! Why a mission stands: what every goal waits for, from the state of a run
//! — one played without the game, or one walked along a trace of the
//! running game ([`super::versus`]).
//!
//! A goal of a mission is an `UIHudObjective` (its line on the screen goes
//! away on a message) or a `Checkpoint` (it starts on a message). From that
//! message the search goes back: who may send it, and what holds each of
//! them — a message that has not come, a variable, a volume nobody entered,
//! a timer, a count that is used up, an object that is switched off or
//! whose stream is not loaded.

use std::collections::HashSet;

use serde::Serialize;

use crate::game::{GameInstance, ResourceIndex};
use crate::hash::string_id;
use crate::workspace::Workspace;
use crate::{Error, Result};

use super::model::{Model, Switch, TimerState};
use super::{Actor, Here, LogicSchema, Msg, Pending, Run, What, hex};

/// What holds an object back from sending.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "hold", content = "value", rename_all = "snake_case")]
pub enum Hold {
    /// One of these messages must come ([`Sender::waits`]).
    Message,
    /// All of these messages must come; how many came, how many there are.
    Messages { came: usize, all: usize },
    /// It sent as often as it may and never sends again.
    UsedUp,
    /// It was taken out of the game.
    Removed,
    /// Its listener is switched off: no message reaches it any more.
    Deaf,
    /// Its stream is not loaded.
    NotLoaded { stream: String },
    /// The player must enter the volume.
    Enter { position: Option<[f32; 3]> },
    /// The volume is switched off: a message must switch it on.
    Off,
    /// A variable has another value. `need` in words: `= 3`, `> 0`.
    Variable {
        name: String,
        now: i32,
        need: String,
    },
    /// A timer runs: seconds left.
    Timer { left: f64 },
    /// It ignores its messages for so many seconds more.
    Locked { left: f64 },
    /// The building must belong to the family (hash); the owner now.
    Owner {
        building: i32,
        family: String,
        now: Option<String>,
    },
    /// The current checkpoint is not the one it wants; the current one.
    Checkpoint { need: String, now: Option<i32> },
    /// A checkpoint waits for its streams.
    Streams,
    /// Whether it sends this message is chance.
    Chance,
    /// It fires once, when its stream loads: that is past.
    Fired,
    /// A script may send it: what it waits for is in its text.
    Script,
    /// The class is not played: what makes it send is not known to the run.
    Skipped { class: String },
}

impl Hold {
    /// Whether it can still send, if what it waits for happens.
    pub fn possible(&self) -> bool {
        !matches!(
            self,
            Self::UsedUp | Self::Removed | Self::Deaf | Self::Fired
        )
    }

    /// Stable names of the kinds, for texts in other languages.
    pub const NAMES: [&'static str; 19] = [
        "message",
        "messages",
        "used_up",
        "removed",
        "deaf",
        "not_loaded",
        "enter",
        "off",
        "variable",
        "timer",
        "locked",
        "owner",
        "owner_unknown",
        "checkpoint",
        "streams",
        "chance",
        "fired",
        "script",
        "skipped",
    ];

    /// The name of the kind and its arguments.
    pub fn parts(&self) -> (&'static str, Vec<(&'static str, String)>) {
        match self {
            Self::Message => ("message", vec![]),
            Self::Messages { came, all } => (
                "messages",
                vec![("came", came.to_string()), ("all", all.to_string())],
            ),
            Self::UsedUp => ("used_up", vec![]),
            Self::Removed => ("removed", vec![]),
            Self::Deaf => ("deaf", vec![]),
            Self::NotLoaded { stream } => ("not_loaded", vec![("stream", stream.clone())]),
            Self::Enter { position } => (
                "enter",
                vec![(
                    "place",
                    position.map_or_else(String::new, |p| {
                        format!(" ({:.1}, {:.1}, {:.1})", p[0], p[1], p[2])
                    }),
                )],
            ),
            Self::Off => ("off", vec![]),
            Self::Variable { name, now, need } => (
                "variable",
                vec![
                    ("name", name.clone()),
                    ("now", now.to_string()),
                    ("need", need.clone()),
                ],
            ),
            Self::Timer { left } => ("timer", vec![("left", format!("{left:.1}"))]),
            Self::Locked { left } => ("locked", vec![("left", format!("{left:.1}"))]),
            Self::Owner {
                building,
                family,
                now,
            } => (
                if now.is_some() {
                    "owner"
                } else {
                    "owner_unknown"
                },
                vec![
                    ("building", building.to_string()),
                    ("family", family.clone()),
                    ("now", now.clone().unwrap_or_default()),
                ],
            ),
            Self::Checkpoint { need, now } => (
                "checkpoint",
                vec![
                    ("need", need.clone()),
                    ("now", now.map_or_else(|| "?".into(), |n| n.to_string())),
                ],
            ),
            Self::Streams => ("streams", vec![]),
            Self::Chance => ("chance", vec![]),
            Self::Fired => ("fired", vec![]),
            Self::Script => ("script", vec![]),
            Self::Skipped { class } => ("skipped", vec![("class", class.clone())]),
        }
    }

    /// What holds it, in words.
    pub fn text(&self) -> String {
        let (name, args) = self.parts();
        let mut t = match name {
            "message" => "waits for a message",
            "messages" => "waits for all of its messages: {came} of {all} came",
            "used_up" => "used up: it never sends again",
            "removed" => "not in the game now (taken out, or never made): it does not send",
            "deaf" => "its listener is switched off: no message reaches it any more",
            "not_loaded" => "its stream {stream} is not loaded",
            "enter" => "waits until the volume is entered{place}",
            "off" => "switched off: waits for a message that switches it on",
            "variable" => "variable {name} is {now}, it must be {need}",
            "timer" => "its timer runs: {left} s left",
            "locked" => "ignores its messages for {left} s more",
            "owner" => "building {building} must belong to {family}, it belongs to {now}",
            "owner_unknown" => "building {building} must belong to {family}",
            "checkpoint" => "the current checkpoint is {now}, it must be {need}",
            "streams" => "waits until the streams of the checkpoint are loaded",
            "chance" => "chance decides whether it sends this message",
            "fired" => "fires once, when its stream loads: that is past",
            "script" => "a Lua script: what it waits for is in its text",
            "skipped" => "{class} is not played in the run: what makes it send is not known",
            _ => name,
        }
        .to_owned();
        for (k, v) in args {
            t = t.replace(&format!("{{{k}}}"), &v);
        }
        t
    }
}

/// An object that may send a message.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sender {
    pub label: String,
    pub class: String,
    pub guid: String,
    /// Index in [`Run::actors`].
    pub actor: usize,
    /// What holds it, all of it at once.
    pub holds: Vec<Hold>,
    /// The messages it waits for.
    pub waits: Vec<Wait>,
}

/// Where a message comes from, when no object of the run sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outside {
    /// The game code sends it.
    Engine,
    /// Nobody of the scope: another stream, a script, a mod, or nobody.
    Nobody,
}

/// A message something waits for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Wait {
    pub message: String,
    /// It is in the queue: seconds until it is sent.
    pub due: Option<f64>,
    /// It was sent before, this many times.
    pub sent: usize,
    pub senders: Vec<Sender>,
    pub outside: Option<Outside>,
    /// Told above already (or too deep): not followed further.
    pub cut: bool,
    /// Whether it can still come at all.
    pub possible: bool,
}

/// What kind of goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalState {
    /// The line is on the screen: it waits to be done.
    Shown,
    /// The line has not been shown yet.
    Hidden,
    /// It was shown and went away: done.
    Done,
    /// It was shown, and its stream has gone since: no message reaches it.
    Gone,
    /// A checkpoint that has not started.
    Checkpoint,
    /// The checkpoint that is the current one.
    Current,
    /// A message asked about.
    Message,
}

impl GoalState {
    pub const ALL: [Self; 7] = [
        Self::Shown,
        Self::Hidden,
        Self::Done,
        Self::Gone,
        Self::Checkpoint,
        Self::Current,
        Self::Message,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Shown => "shown",
            Self::Hidden => "hidden",
            Self::Done => "done",
            Self::Gone => "gone",
            Self::Checkpoint => "checkpoint",
            Self::Current => "current",
            Self::Message => "message",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Shown => "on the screen, waits to be done",
            Self::Hidden => "not shown yet",
            Self::Done => "done",
            Self::Gone => "was shown; its stream is not loaded any more",
            Self::Checkpoint => "has not started",
            Self::Current => "the current checkpoint",
            Self::Message => "message",
        }
    }
}

/// A goal and what it waits for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Goal {
    pub label: String,
    /// Index of the object in [`Run::actors`].
    pub actor: Option<usize>,
    /// Hash of its text in the tables of strings.
    pub text_id: Option<u32>,
    /// The text, when somebody looked it up ([`name_goals`]).
    pub text: Option<String>,
    pub state: GoalState,
    /// What it waits for; none — nothing: it is done, or it names no
    /// message.
    pub wait: Option<Wait>,
}

/// How deep the search for senders goes.
const DEPTH: usize = 8;

/// What every goal of the run waits for; with `message`, what that message
/// waits for instead.
pub fn why(run: &Run, message: Option<&str>) -> Vec<Goal> {
    let mut search = Search {
        run,
        told: HashSet::new(),
    };
    if let Some(m) = message {
        let m = Msg::new(m);
        return vec![Goal {
            label: m.name.clone(),
            actor: None,
            text_id: None,
            text: None,
            state: GoalState::Message,
            wait: Some(search.wait(&m, 0)),
        }];
    }
    let mut out = Vec::new();
    for (i, a) in run.actors().iter().enumerate() {
        if a.class != "UIHudObjective" {
            continue;
        }
        let pin = |name: &str| {
            a.listens
                .iter()
                .find(|(_, p)| p == name)
                .map(|(m, _)| m.clone())
        };
        let (show, hide) = (pin("show"), pin("hide"));
        let last = |m: &Option<Msg>| m.as_ref().and_then(|m| search.last_sent(m.hash));
        let state = match (last(&show), last(&hide)) {
            (Some(s), Some(h)) if h > s => GoalState::Done,
            (Some(_), _) => GoalState::Shown,
            (None, _) => GoalState::Hidden,
        };
        // The running game says which goal is on the screen.
        let state = match run.on_screen {
            Some(t) if t != 0 && a.text_id == Some(t) && a.here == Here::Yes => GoalState::Shown,
            _ if state == GoalState::Shown && a.here != Here::Yes => GoalState::Gone,
            _ => state,
        };
        let waits = match state {
            GoalState::Shown => hide,
            GoalState::Hidden => show,
            _ => None,
        };
        search.told.clear();
        out.push(Goal {
            label: a.label(),
            actor: Some(i),
            text_id: a.text_id,
            text: None,
            state,
            wait: waits.map(|m| search.wait(&m, 0)),
        });
    }
    for (i, a) in run.actors().iter().enumerate() {
        let Model::Checkpoint { load, waiting, .. } = &a.model else {
            continue;
        };
        let current = run.checkpoint_actor == Some(i);
        search.told.clear();
        let wait = match load {
            Some(m) if !current && !waiting => Some(search.wait(m, 0)),
            _ => None,
        };
        // Of the checkpoints of a whole city only those the logic leads to.
        if !current && wait.as_ref().is_none_or(|w| w.senders.is_empty()) {
            continue;
        }
        out.push(Goal {
            label: match a.model {
                Model::Checkpoint { number, .. } => format!("checkpoint {number}"),
                _ => a.label(),
            },
            actor: Some(i),
            text_id: None,
            text: None,
            state: if current {
                GoalState::Current
            } else {
                GoalState::Checkpoint
            },
            wait,
        });
    }
    out.sort_by_key(|g| match g.state {
        GoalState::Shown => 0,
        GoalState::Message => 1,
        GoalState::Current => 2,
        GoalState::Checkpoint => 3,
        GoalState::Hidden => 4,
        GoalState::Gone => 5,
        GoalState::Done => 6,
    });
    out
}

/// Where the state asked about comes from.
pub enum StateOf<'a> {
    /// A run without the game after these inputs ([`super::parse_inputs`])
    /// and so many seconds.
    Run { events: &'a [String], wait: f64 },
    /// The end of a trace of the game.
    Trace(&'a crate::live::record::GameTrace),
    /// The running game.
    Game(&'a mut crate::live::Client),
}

/// Loads the logic of a scope, brings it into the state and asks it. The
/// second part are warnings of the load.
pub fn ask(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    scope: &str,
    state: StateOf<'_>,
    message: Option<&str>,
) -> Result<(Vec<Goal>, Vec<String>)> {
    let (run, warnings) = match state {
        StateOf::Run { events, wait } => {
            let mut spec = super::RunSpec::new(scope);
            spec.events = events.to_vec();
            let (mut run, warnings) = spec.prepare(game, index, ws)?;
            let last = super::parse_inputs(events)?.last().map_or(0.0, |(t, _)| *t);
            run.run(super::Until::Time(last + wait.max(0.0)), 200_000);
            (run, warnings)
        }
        state => {
            let spec = crate::logic_graph::ScopeSpec::parse(game, scope)?;
            let (input, warnings) = super::load(game, index, ws, &spec)?;
            let run = match state {
                StateOf::Trace(t) => super::versus::versus(input, t).1,
                StateOf::Game(client) => super::state::of_game(input, client)
                    .map_err(|e| Error::InvalidArgument(e.to_string()))?,
                StateOf::Run { .. } => unreachable!("taken above"),
            };
            let warnings = warnings
                .iter()
                .map(|(l, e)| {
                    format!(
                        "{}#{}: {e}",
                        game.streams()[l.stream].stream_name(),
                        l.resource
                    )
                })
                .collect();
            (run, warnings)
        }
    };
    let mut goals = why(&run, message);
    let ids: Vec<u32> = goals.iter().filter_map(|g| g.text_id).collect();
    if !ids.is_empty() {
        let texts = crate::mission::texts(game, index, ws, &ids)?;
        name_goals(&mut goals, &|id| texts.get(&id).cloned());
    }
    Ok((goals, warnings))
}

/// Gives the goals their texts.
pub fn name_goals(goals: &mut [Goal], text: &dyn Fn(u32) -> Option<String>) {
    for g in goals {
        g.text = g.text_id.and_then(text);
    }
}

struct Search<'a> {
    run: &'a Run,
    /// Messages told about in this goal already.
    told: HashSet<u32>,
}

impl Search<'_> {
    fn last_sent(&self, hash: u32) -> Option<u64> {
        let h = hex(hash);
        self.run
            .journal()
            .iter()
            .rev()
            .find(|e| matches!(&e.what, What::Send { hash, .. } if *hash == h))
            .map(|e| e.seq)
    }

    fn wait(&mut self, m: &Msg, depth: usize) -> Wait {
        let run = self.run;
        let h = hex(m.hash);
        let sent = run
            .journal()
            .iter()
            .filter(|e| matches!(&e.what, What::Send { hash, .. } if *hash == h))
            .count();
        let due = run.pending.values().find_map(|(t, p)| match p {
            Pending::Send { msg, .. } if msg.hash == m.hash => Some((t - run.time()).max(0.0)),
            _ => None,
        });
        let mut w = Wait {
            message: m.name.clone(),
            due,
            sent,
            senders: Vec::new(),
            outside: None,
            cut: false,
            possible: true,
        };
        if !self.told.insert(m.hash) || depth >= DEPTH {
            w.cut = true;
            return w;
        }
        for (i, a) in run.actors().iter().enumerate() {
            if a.sends.iter().any(|(s, _)| s.hash == m.hash) || run.script_says(a, m.hash) {
                w.senders.push(self.sender(i, a, m, depth));
            }
        }
        if w.senders.is_empty() {
            w.outside = Some(if LogicSchema::gf2().engine_message(m.hash).is_some() {
                Outside::Engine
            } else {
                Outside::Nobody
            });
        }
        w.possible = due.is_some()
            || w.outside.is_some()
            || w.senders.iter().any(|s| {
                s.holds.iter().all(Hold::possible)
                    && (s.waits.is_empty()
                        || s.waits.iter().any(|w| w.possible)
                        // Its stream starts anew when it loads.
                        || s.holds.iter().any(|h| matches!(h, Hold::NotLoaded { .. })))
            });
        // The nearest first: what may still come, then what never will.
        w.senders
            .sort_by_key(|s| !s.holds.iter().all(Hold::possible));
        w
    }

    fn sender(&mut self, i: usize, a: &Actor, m: &Msg, depth: usize) -> Sender {
        let run = self.run;
        let mut holds: Vec<Hold> = Vec::new();
        // The messages that wake it.
        let mut wake: Vec<Msg> = Vec::new();
        match a.here {
            Here::Yes => {}
            Here::NotLoaded => holds.push(Hold::NotLoaded {
                stream: a.stream.clone(),
            }),
            Here::Removed => holds.push(Hold::Removed),
        }
        let value = |v: &Option<u32>| {
            v.map(|h| {
                (
                    run.variable_name(h).map_or_else(|| hex(h), str::to_owned),
                    run.variable(h).unwrap_or(0),
                    h,
                )
            })
        };
        match &a.model {
            Model::MultiManager {
                trigger, remaining, ..
            } => {
                if *remaining == 0 {
                    holds.push(Hold::UsedUp);
                }
                wake.extend(trigger.clone());
            }
            Model::MessageRelay { trigger, .. } | Model::Remover { trigger, .. } => {
                wake.extend(trigger.clone());
            }
            Model::AndGate {
                conditions, got, ..
            } => {
                let all: Vec<(usize, &Msg)> = conditions
                    .iter()
                    .enumerate()
                    .filter_map(|(n, c)| c.as_ref().map(|c| (n, c)))
                    .collect();
                holds.push(Hold::Messages {
                    came: got.count_ones() as usize,
                    all: all.len(),
                });
                wake.extend(
                    all.into_iter()
                        .filter(|(n, _)| got & (1 << n) == 0)
                        .map(|(_, c)| c.clone()),
                );
            }
            Model::OrGate {
                conditions,
                locked_until,
                ..
            } => {
                if *locked_until > run.time() {
                    holds.push(Hold::Locked {
                        left: locked_until - run.time(),
                    });
                }
                wake.extend(conditions.iter().flatten().cloned());
            }
            Model::TriggerAuto { fired, .. } => {
                if *fired {
                    holds.push(Hold::Fired);
                }
            }
            Model::TriggerRandom { trigger, .. } => {
                holds.push(Hold::Chance);
                wake.extend(trigger.clone());
            }
            Model::VariableOperator { .. } => {}
            Model::VariableSwitch {
                trigger,
                variable,
                default,
                cases,
            } => {
                if let Some((name, now, h)) = value(variable) {
                    let mut needs: Vec<String> = cases
                        .iter()
                        .filter(|(_, o)| o.msg.hash == m.hash)
                        .map(|(v, _)| v.to_string())
                        .collect();
                    let met = needs.iter().any(|n| *n == now.to_string())
                        || (default.as_ref().is_some_and(|d| d.msg.hash == m.hash)
                            && cases.iter().all(|(v, _)| *v != now));
                    if !met {
                        if needs.is_empty() {
                            needs = vec![format!(
                                "none of {}",
                                cases
                                    .iter()
                                    .map(|(v, _)| v.to_string())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )];
                        }
                        holds.push(Hold::Variable {
                            name,
                            now,
                            need: needs.join(" / "),
                        });
                        wake.extend(self.writers(h));
                    }
                }
                wake.extend(trigger.clone());
            }
            Model::VariableWatcher {
                activate,
                variable,
                comparison,
                value: want,
                active,
                fired,
                max_fires,
                ..
            } => {
                if *max_fires != 0 && *fired as u32 >= *max_fires as u32 && !*active {
                    holds.push(Hold::UsedUp);
                }
                if let Some((name, now, h)) = value(variable) {
                    let met = (*comparison & 2 != 0 && now == *want)
                        || (*comparison & 1 != 0 && now < *want)
                        || (*comparison & 4 != 0 && now > *want);
                    if !met {
                        let sign = match comparison & 7 {
                            1 => "< ",
                            3 => "<= ",
                            4 => "> ",
                            5 => "!= ",
                            6 => ">= ",
                            _ => "",
                        };
                        holds.push(Hold::Variable {
                            name,
                            now,
                            need: format!("{sign}{want}"),
                        });
                        wake.extend(self.writers(h));
                    }
                }
                if !*active {
                    wake.extend(activate.clone());
                }
            }
            Model::MissionTimer {
                start,
                stop,
                on_stopped,
                state,
                ..
            } => match state {
                TimerState::Running { due, .. }
                    if on_stopped.as_ref().is_none_or(|s| s.hash != m.hash) =>
                {
                    holds.push(Hold::Timer {
                        left: (due - run.time()).max(0.0),
                    });
                }
                _ if on_stopped.as_ref().is_some_and(|s| s.hash == m.hash) => {
                    wake.extend(stop.clone());
                }
                _ => wake.extend(start.clone()),
            },
            Model::TestCheckpoint {
                test,
                comparison,
                checkpoint,
                on_true,
                ..
            } => {
                let yes = on_true.as_ref().is_some_and(|t| t.hash == m.hash);
                let sign = match (*comparison, yes) {
                    (0, true) => "> ",
                    (1, true) => ">= ",
                    (3, true) => "<= ",
                    (4, true) => "< ",
                    (0, false) => "<= ",
                    (1, false) => "< ",
                    (3, false) => "> ",
                    (4, false) => ">= ",
                    (_, false) => "not ",
                    _ => "",
                };
                let met = run.checkpoint().is_some_and(|c| {
                    let c = c as u32;
                    let v = *checkpoint as u32;
                    yes == match *comparison {
                        0 => v < c,
                        1 => v <= c,
                        2 => c == v,
                        3 => c <= v,
                        4 => c < v,
                        _ => false,
                    }
                });
                if !met {
                    holds.push(Hold::Checkpoint {
                        need: format!("{sign}{checkpoint}"),
                        now: run.checkpoint(),
                    });
                }
                wake.extend(test.clone());
            }
            Model::Trigger {
                enable,
                toggle,
                switch,
                remaining,
                ..
            } => {
                if *remaining == Some(0) {
                    holds.push(Hold::UsedUp);
                } else if *switch == Switch::Off {
                    holds.push(Hold::Off);
                    wake.extend(enable.clone());
                    wake.extend(toggle.clone());
                } else {
                    holds.push(Hold::Enter {
                        position: a.position,
                    });
                }
            }
            Model::Checkpoint {
                load,
                waiting,
                on_restarted,
                ..
            } => {
                if *waiting {
                    holds.push(Hold::Streams);
                }
                let only_again = on_restarted.as_ref().is_some_and(|r| r.hash == m.hash);
                if !only_again {
                    wake.extend(load.clone());
                }
            }
            Model::CheckpointFailure { fail, .. } => wake.extend(fail.clone()),
            Model::TestOwnership {
                test,
                building,
                family,
                on_true,
                on_change,
                ..
            } => {
                let yes = on_true.as_ref().is_some_and(|t| t.hash == m.hash);
                let owner = run.owner(*building);
                if owner.is_none_or(|o| (o == *family) != yes) {
                    let name = family_name(*family);
                    holds.push(Hold::Owner {
                        building: *building,
                        family: if yes { name } else { format!("not {name}") },
                        now: owner.map(family_name),
                    });
                }
                if !*on_change {
                    wake.extend(test.clone());
                }
            }
            Model::LuaScript { start, .. } => {
                holds.push(Hold::Script);
                wake.extend(start.clone());
            }
            Model::BlackBox => {
                holds.push(Hold::Skipped {
                    class: a.class.clone(),
                });
                wake.extend(
                    a.listens
                        .iter()
                        .filter(|(_, pin)| pin != "hide" && pin != "disable" && pin != "stop")
                        .map(|(m, _)| m.clone()),
                );
            }
        }
        if a.deaf
            && a.here == Here::Yes
            && !holds
                .iter()
                .any(|h| matches!(h, Hold::UsedUp | Hold::Fired))
        {
            holds.push(Hold::Deaf);
        }
        if holds.is_empty() && !wake.is_empty() {
            holds.push(Hold::Message);
        }
        wake.dedup_by_key(|m| m.hash);
        // What never sends again needs no further search.
        let waits = if holds.iter().all(Hold::possible) {
            wake.iter().map(|w| self.wait(w, depth + 1)).collect()
        } else {
            Vec::new()
        };
        Sender {
            label: a.label(),
            class: a.class.clone(),
            guid: a.guid.to_string(),
            actor: i,
            holds,
            waits,
        }
    }

    /// Messages that make somebody write a variable.
    fn writers(&self, variable: u32) -> Vec<Msg> {
        self.run
            .actors()
            .iter()
            .filter_map(|a| match &a.model {
                Model::VariableOperator {
                    trigger: Some(t),
                    variable: Some(v),
                    ..
                } if *v == variable => Some(t.clone()),
                _ => None,
            })
            .collect()
    }
}

/// The name of a family by its hash.
fn family_name(hash: u32) -> String {
    [
        "corleone", "rosato", "granados", "mangano", "almeida", "cia",
    ]
    .iter()
    .find(|n| string_id(n) == hash)
    .map_or_else(|| hex(hash), |n| (*n).to_owned())
}

impl Run {
    /// Whether a script of the run has the name of a message in its text.
    fn script_says(&self, a: &Actor, hash: u32) -> bool {
        let Model::LuaScript {
            resource: Some(id), ..
        } = &a.model
        else {
            return false;
        };
        let Some(chunk) = self
            .chunks
            .get(id)
            .and_then(|d| crate::resource::lua::Chunk::parse(d).ok())
        else {
            return false;
        };
        let mut found = false;
        crate::script::check::strings(&chunk, &mut |s| found |= string_id(s) == hash);
        found && !a.listens.iter().any(|(m, _)| m.hash == hash)
    }
}

/// The goals as text, a line each.
pub fn lines(goals: &[Goal]) -> Vec<String> {
    let mut out = Vec::new();
    if goals.is_empty() {
        out.push("no goal: the logic has no UIHudObjective and leads to no checkpoint".into());
    }
    for g in goals {
        let text = g
            .text
            .as_ref()
            .map(|t| format!(" \"{t}\""))
            .unwrap_or_default();
        let dead = g.wait.as_ref().is_some_and(|w| !w.possible);
        out.push(format!(
            "{}{text}: {}{}",
            g.label,
            g.state.text(),
            if dead {
                " — and it never will be: nothing that could do it can happen any more"
            } else {
                ""
            }
        ));
        if let Some(w) = &g.wait {
            wait_lines(w, 1, &mut out);
        }
    }
    out
}

fn wait_lines(w: &Wait, depth: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(depth);
    let mut t = format!("{pad}waits for {}", w.message);
    if let Some(d) = w.due {
        t += &format!(" — comes in {d:.1} s");
    }
    if w.sent > 0 {
        t += &format!(" (sent {} time(s) before)", w.sent);
    }
    match w.outside {
        Some(Outside::Engine) => t += " — the game code sends it",
        Some(Outside::Nobody) => {
            t += " — nobody here sends it: another stream, a script, a mod, or nobody";
        }
        None => {}
    }
    if w.cut {
        t += " …";
    }
    out.push(t);
    for s in &w.senders {
        out.push(format!(
            "{pad}  {} {}",
            s.label,
            s.holds
                .iter()
                .map(Hold::text)
                .collect::<Vec<_>>()
                .join("; ")
        ));
        for w in &s.waits {
            wait_lines(w, depth + 2, out);
        }
    }
}

/// The leaves of the search: what must happen in the world, or can never
/// happen. For a short answer.
pub fn needs(w: &Wait) -> Vec<(String, Hold)> {
    fn walk(w: &Wait, out: &mut Vec<(String, Hold)>) {
        for s in &w.senders {
            for h in &s.holds {
                let leaf = !matches!(
                    h,
                    Hold::Message | Hold::Messages { .. } | Hold::Off | Hold::Chance
                );
                if leaf && !out.iter().any(|(l, x)| *l == s.label && x == h) {
                    out.push((s.label.clone(), h.clone()));
                }
            }
            for w in &s.waits {
                walk(w, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(w, &mut out);
    out
}

/// Class of the packet of `UIHudObjective` that names its text.
pub(super) fn text_id(class_name: &str, a: &super::model::Attrs<'_>) -> Option<u32> {
    (class_name == "UIHudObjective")
        .then(|| a.int(string_id("UIHudObjective"), 3))
        .flatten()
        .map(|h| h as u32)
}
