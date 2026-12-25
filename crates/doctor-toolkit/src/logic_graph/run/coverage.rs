//! How much of the game's logic a run plays: for every object whether its
//! class has a model, what the model leaves out and why, and what that costs
//! the chain of messages — a skipped object that only acts in the world
//! loses nothing, one that may send a message can stop the mission there.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use serde::Serialize;

use crate::game_types::behavior::Behaviors;
use crate::hash::string_id;
use crate::resource::lua::Chunk;
use crate::script::sim::{self, Sim};

use super::model::{Attrs, class};
use super::{Actor, Here, LogicSchema, Model, Run, Took, What};

/// How much of an object's behaviour the run plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Everything that matters to the logic.
    Modelled,
    /// The model leaves something out ([`Gap`]).
    Partly,
    /// Messages arrive, nothing follows.
    Skipped,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Self::Modelled => "modelled",
            Self::Partly => "partly",
            Self::Skipped => "skipped",
        }
    }
}

/// Why a run says less about an object than the game does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(tag = "gap", content = "value", rename_all = "snake_case")]
pub enum Gap {
    /// The code of the class was not read.
    NotRead,
    /// The code of the class was read (`data/gf2/class_behavior.toml`), but
    /// the run does not play it.
    ReadNotPlayed,
    /// A relay to a named group of the engine: who is in the group at the
    /// moment is not known.
    GroupTarget,
    /// The choice is random: the game's own state of `rand()` is not known.
    Random,
    /// The count of uses is kept in the save: the run starts from the file.
    SavedCount,
    /// The volume sends another message when it is entered from behind: the
    /// run does not tell the sides apart.
    ReverseSide,
    /// The volume repeats a message while the player is inside.
    WhileInside,
    /// The volume answers to a certain object only: the run does not check
    /// who enters.
    OnlyEntity,
    /// The volume answers to characters or cars, not to the player.
    NotPlayer,
    /// The streams of the checkpoint are taken as loaded at once.
    StreamsAtOnce,
    /// After a failure the game waits for the player.
    WaitsForPlayer,
    /// The script resource was not found.
    NoScript,
    /// The Lua resource cannot be read.
    BadScript,
    /// The script asks the game for values the run answers with a stand-in.
    LuaAnswers(Vec<String>),
    /// The script gives the game a function or a message to call back with:
    /// the run never calls it.
    LuaCallbacks(Vec<String>),
    /// The script uses functions the run does not have: it stops there.
    LuaMissing(Vec<String>),
}

impl Gap {
    /// A stable name and the argument, for texts in other languages.
    pub fn parts(&self) -> (&'static str, String) {
        match self {
            Self::NotRead => ("not_read", String::new()),
            Self::ReadNotPlayed => ("read_not_played", String::new()),
            Self::GroupTarget => ("group_target", String::new()),
            Self::Random => ("random", String::new()),
            Self::SavedCount => ("saved_count", String::new()),
            Self::ReverseSide => ("reverse_side", String::new()),
            Self::WhileInside => ("while_inside", String::new()),
            Self::OnlyEntity => ("only_entity", String::new()),
            Self::NotPlayer => ("not_player", String::new()),
            Self::StreamsAtOnce => ("streams_at_once", String::new()),
            Self::WaitsForPlayer => ("waits_for_player", String::new()),
            Self::NoScript => ("no_script", String::new()),
            Self::BadScript => ("bad_script", String::new()),
            Self::LuaAnswers(f) => ("lua_answers", f.join(", ")),
            Self::LuaCallbacks(f) => ("lua_callbacks", f.join(", ")),
            Self::LuaMissing(f) => ("lua_missing", f.join(", ")),
        }
    }

    /// Every name [`Self::parts`] gives.
    pub const NAMES: [&'static str; 16] = [
        "not_read",
        "read_not_played",
        "group_target",
        "random",
        "saved_count",
        "reverse_side",
        "while_inside",
        "only_entity",
        "not_player",
        "streams_at_once",
        "waits_for_player",
        "no_script",
        "bad_script",
        "lua_answers",
        "lua_callbacks",
        "lua_missing",
    ];

    /// The reason in words.
    pub fn text(&self) -> String {
        match self {
            Self::NotRead => "the code of this class was not read".into(),
            Self::ReadNotPlayed => {
                "the code of this class was read, but the run does not play it".into()
            }
            Self::GroupTarget => {
                "it relays to a named group of the engine: who is in it is not known".into()
            }
            Self::Random => "the choice is random: the game may choose another way".into(),
            Self::SavedCount => {
                "how often it was used is kept in the save: the run starts from the file".into()
            }
            Self::ReverseSide => {
                "it has another message for coming from behind: the run does not tell the sides apart"
                    .into()
            }
            Self::WhileInside => {
                "it repeats a message while the player is inside: the run does not".into()
            }
            Self::OnlyEntity => {
                "it answers to a certain object only: the run does not check who enters".into()
            }
            Self::NotPlayer => {
                "it answers to characters or cars, not to the player: the run does not check who enters"
                    .into()
            }
            Self::StreamsAtOnce => "its streams are taken as loaded at once".into(),
            Self::WaitsForPlayer => "the game waits for the player to press Continue".into(),
            Self::NoScript => "its Lua resource was not found: the script does not run".into(),
            Self::BadScript => "its Lua resource cannot be read".into(),
            Self::LuaAnswers(f) => format!(
                "the script asks the game for values the run does not have: {}",
                f.join(", ")
            ),
            Self::LuaCallbacks(f) => format!(
                "the game would call the script back; the run does not: {}",
                f.join(", ")
            ),
            Self::LuaMissing(f) => format!(
                "the script calls functions the run does not have: {}",
                f.join(", ")
            ),
        }
    }
}

/// Functions the game gives to Lua that the mock does not have.
fn missing_functions() -> &'static HashSet<String> {
    static MISSING: OnceLock<HashSet<String>> = OnceLock::new();
    MISSING.get_or_init(|| {
        let sim = Sim::new();
        crate::game_types::lua_api::lua_api()
            .functions
            .iter()
            .filter(|f| f.owner.is_empty() || f.owner == "_G")
            .filter(|f| !sim.has_global(&f.name))
            .map(|f| f.name.clone())
            .collect()
    })
}

/// What a Lua chunk does that the run cannot.
pub fn script_gaps(data: &[u8]) -> Vec<Gap> {
    let Ok(chunk) = Chunk::parse(data) else {
        return vec![Gap::BadScript];
    };
    let used = crate::script::check::used_globals(&chunk);
    let list = |test: &dyn Fn(&str) -> bool| -> Vec<String> {
        used.iter().filter(|n| test(n)).cloned().collect()
    };
    let missing = missing_functions();
    let mut out = Vec::new();
    for (names, gap) in [
        (
            list(&|n| sim::ANSWERS.contains(&n)),
            Gap::LuaAnswers as fn(Vec<String>) -> Gap,
        ),
        (list(&|n| sim::CALLBACKS.contains(&n)), Gap::LuaCallbacks),
        (list(&|n| missing.contains(n)), Gap::LuaMissing),
    ] {
        if !names.is_empty() {
            out.push(gap(names));
        }
    }
    out
}

/// What the model of an object leaves out.
pub(super) fn gaps(
    model: &Model,
    class_name: &str,
    a: &Attrs<'_>,
    chunks: &HashMap<u32, Vec<u8>>,
) -> Vec<Gap> {
    let mut out = Vec::new();
    match model {
        Model::MultiManager { remaining, .. } => {
            if *remaining > 0 && a.int(class::MULTI_MANAGER, 2).unwrap_or(0) & 2 != 0 {
                out.push(Gap::SavedCount);
            }
        }
        Model::TriggerRandom { choices, .. } => {
            if choices.iter().filter(|(w, _)| *w > 0.0).count() > 1 {
                out.push(Gap::Random);
            }
        }
        Model::Trigger { .. } => {
            if a.msg(class::TRIGGER_BASE, 7).is_some() {
                out.push(Gap::ReverseSide);
            }
            if a.msg(class::ENTER_EXIT_TRIGGER, 2).is_some() {
                out.push(Gap::WhileInside);
            }
            if a.guid(class::TRIGGER_FILTER, 1).is_some() {
                out.push(Gap::OnlyEntity);
            }
            // Bits 1, 2 and 4: anybody, the player on foot, the player in a
            // car (`0x00903E60`).
            if a.int(class::TRIGGER_FILTER, 0)
                .is_some_and(|who| who & 7 == 0)
            {
                out.push(Gap::NotPlayer);
            }
        }
        Model::Checkpoint { streams: true, .. } => out.push(Gap::StreamsAtOnce),
        Model::CheckpointFailure { .. } => out.push(Gap::WaitsForPlayer),
        Model::LuaScript { resource, .. } => match resource.and_then(|id| chunks.get(&id)) {
            Some(data) => out.extend(script_gaps(data)),
            None => out.push(Gap::NoScript),
        },
        Model::BlackBox => {
            if class_name == "MessageRelay" {
                out.push(Gap::GroupTarget);
            } else if Behaviors::gf2().class(a.object.class).is_some() {
                out.push(Gap::ReadNotPlayed);
            } else {
                out.push(Gap::NotRead);
            }
        }
        _ => {}
    }
    out
}

impl Actor {
    /// How much of this object the run plays.
    pub fn level(&self) -> Level {
        if self.model.is_black_box() {
            Level::Skipped
        } else if self.gaps.is_empty() {
            Level::Modelled
        } else {
            Level::Partly
        }
    }
}

/// The objects of one class in a [`Coverage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClassCoverage {
    pub class: String,
    pub level: Level,
    pub objects: usize,
    /// Of them, how many have a message to send.
    pub senders: usize,
    pub gaps: Vec<Gap>,
}

/// A message that a skipped object may send and the logic waits for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lost {
    pub message: String,
    /// Skipped objects that may send it (indices of [`Run::actors`]).
    pub from: Vec<usize>,
    /// Objects of the run that wait for it.
    pub to: Vec<usize>,
    /// A modelled object sends it too.
    pub elsewhere: bool,
}

/// Who a message the logic waits for comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Sources {
    /// Messages somebody of the scope waits for.
    pub awaited: usize,
    /// Of them: a modelled object may send it.
    pub played: usize,
    /// Only skipped objects of the scope may send it.
    pub skipped: usize,
    /// The game code sends it.
    pub engine: Vec<String>,
    /// Nobody in the scope sends it: another stream, a script, the player.
    pub outside: Vec<String>,
}

/// How much of a scope the run covers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Coverage {
    pub objects: usize,
    pub modelled: usize,
    pub partly: usize,
    /// Skipped objects without a message to send: they act in the world, and
    /// the chain of messages loses nothing.
    pub skipped_silent: usize,
    /// Skipped objects that may send a message.
    pub skipped_senders: usize,
    /// Percent of the objects that matter to the chain of messages (all but
    /// the silent ones) the run plays, partly counted as half.
    pub percent: u32,
    pub classes: Vec<ClassCoverage>,
    pub lost: Vec<Lost>,
    pub sources: Sources,
    /// Deliveries of the run by level: modelled, partly, skipped, given by
    /// the user.
    pub steps: [usize; 4],
}

impl Coverage {
    /// The coverage of a run: of its objects, and of the steps it made.
    pub fn of(run: &Run) -> Self {
        let schema = LogicSchema::gf2();
        let mut classes: BTreeMap<(Level, String), ClassCoverage> = BTreeMap::new();
        let mut waited: BTreeMap<u32, (String, Vec<usize>)> = BTreeMap::new();
        let mut sent: BTreeMap<u32, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
        let mut c = Self {
            objects: 0,
            modelled: 0,
            partly: 0,
            skipped_silent: 0,
            skipped_senders: 0,
            percent: 100,
            classes: Vec::new(),
            lost: Vec::new(),
            sources: Sources::default(),
            steps: [0; 4],
        };
        for (i, a) in run.actors().iter().enumerate() {
            let level = a.level();
            for (m, _) in &a.sends {
                let e = sent.entry(m.hash).or_default();
                if level == Level::Skipped {
                    e.1.push(i);
                } else {
                    e.0.push(i);
                }
            }
            // A skipped object that hears a message is no loss by itself;
            // the messages the logic waits for are those of played objects.
            if level != Level::Skipped {
                for (m, pin) in &a.listens {
                    if pin == "(implicit)" {
                        continue;
                    }
                    waited
                        .entry(m.hash)
                        .or_insert_with(|| (m.name.clone(), Vec::new()))
                        .1
                        .push(i);
                }
            }
            if a.outside {
                continue;
            }
            c.objects += 1;
            match level {
                Level::Modelled => c.modelled += 1,
                Level::Partly => c.partly += 1,
                Level::Skipped if a.sends.is_empty() => c.skipped_silent += 1,
                Level::Skipped => c.skipped_senders += 1,
            }
            let row = classes
                .entry((level, a.class.clone()))
                .or_insert_with(|| ClassCoverage {
                    class: a.class.clone(),
                    level,
                    objects: 0,
                    senders: 0,
                    gaps: Vec::new(),
                });
            row.objects += 1;
            row.senders += usize::from(!a.sends.is_empty());
            for g in &a.gaps {
                if !row.gaps.contains(g) {
                    row.gaps.push(g.clone());
                }
            }
        }
        let matter = c.modelled + c.partly + c.skipped_senders;
        if matter > 0 {
            c.percent = ((2 * c.modelled + c.partly) * 100 / (2 * matter)) as u32;
        }
        let mut rows: Vec<ClassCoverage> = classes.into_values().collect();
        rows.sort_by(|a, b| {
            (
                std::cmp::Reverse(a.level),
                std::cmp::Reverse(a.objects),
                &a.class,
            )
                .cmp(&(
                    std::cmp::Reverse(b.level),
                    std::cmp::Reverse(b.objects),
                    &b.class,
                ))
        });
        c.classes = rows;
        let spoken: BTreeSet<u32> = run.lua_messages();
        for (hash, (name, to)) in waited {
            c.sources.awaited += 1;
            let (played, skipped) = sent.remove(&hash).unwrap_or_default();
            if !played.is_empty() || spoken.contains(&hash) {
                c.sources.played += 1;
            } else if !skipped.is_empty() {
                c.sources.skipped += 1;
            } else if schema.engine_message(hash).is_some() {
                c.sources.engine.push(name.clone());
            } else {
                c.sources.outside.push(name.clone());
            }
            if !skipped.is_empty() {
                c.lost.push(Lost {
                    message: name,
                    from: skipped,
                    to,
                    elsewhere: !played.is_empty(),
                });
            }
        }
        c.lost
            .sort_by(|a, b| (a.elsewhere, &a.message).cmp(&(b.elsewhere, &b.message)));
        for e in run.journal() {
            if let What::Deliver { took, .. } = &e.what {
                c.steps[match took {
                    Took::Known => 0,
                    Took::Partly => 1,
                    Took::Unknown => 2,
                    Took::Manual => 3,
                }] += 1;
            }
        }
        c
    }

    /// The summary in one line.
    pub fn line(&self) -> String {
        format!(
            "the run plays {}% of the logic: {} object(s) modelled, {} partly, {} skipped that may \
             send a message, {} skipped that only act in the world",
            self.percent, self.modelled, self.partly, self.skipped_senders, self.skipped_silent
        )
    }

    /// The whole coverage as text, a line each.
    pub fn lines(&self, run: &Run) -> Vec<String> {
        let mut out = vec![self.line()];
        let s = &self.sources;
        out.push(format!(
            "messages the logic waits for: {}; a played object may send {}, only skipped ones {}, \
             the game code {}, nobody here {}",
            s.awaited,
            s.played,
            s.skipped,
            s.engine.len(),
            s.outside.len()
        ));
        out.push(format!(
            "deliveries in this run: {} modelled, {} partly, {} skipped, {} by given reactions",
            self.steps[0], self.steps[1], self.steps[2], self.steps[3]
        ));
        out.push("classes:".into());
        for r in &self.classes {
            let why: Vec<String> = r.gaps.iter().map(Gap::text).collect();
            let sends = if r.level == Level::Skipped {
                if r.senders == 0 && r.gaps.contains(&Gap::NotRead) {
                    "; names no message to send".to_owned()
                } else if r.senders == 0 {
                    "; sends no message".to_owned()
                } else {
                    format!("; {} may send a message", r.senders)
                }
            } else {
                String::new()
            };
            out.push(format!(
                "  {:<9} {:>4} {}{sends}{}",
                r.level.name(),
                r.objects,
                r.class,
                if why.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", why.join("; "))
                }
            ));
        }
        if !self.lost.is_empty() {
            out.push(
                "the chain may stop in the run (a skipped object sends it in the game):".into(),
            );
            for l in &self.lost {
                let label = |i: &usize| run.actors()[*i].label();
                out.push(format!(
                    "  {} ← {}{} → {}",
                    l.message,
                    short(&l.from.iter().map(label).collect::<Vec<_>>()),
                    if l.elsewhere {
                        " (a played object sends it too)"
                    } else {
                        ""
                    },
                    short(&l.to.iter().map(label).collect::<Vec<_>>())
                ));
            }
        }
        for (what, list) in [
            ("sent by the game code", &s.engine),
            ("sent by nobody of the scope", &s.outside),
        ] {
            if !list.is_empty() {
                out.push(format!("{what}: {}", list.join(", ")));
            }
        }
        out.extend(NOTES.iter().map(|n| format!("note: {n}")));
        out
    }
}

/// What no run knows, whatever the classes.
pub const NOTES: [&str; 3] = [
    "the player is not in the run: entering a volume, a purchase, a kill, an answer in a dialogue are inputs",
    "variables start from the dictionaries of the game, not from a save",
    "the data word of a message (who caused it) is not carried along",
];

/// The first four of a list and how many more there are.
pub(crate) fn short(list: &[String]) -> String {
    const SHOWN: usize = 4;
    if list.len() <= SHOWN {
        return list.join(", ");
    }
    format!(
        "{} and {} more",
        list[..SHOWN].join(", "),
        list.len() - SHOWN
    )
}

impl Run {
    /// Hashes of the strings of the scripts of the run: any of them may be
    /// the name of a message the script sends.
    fn lua_messages(&self) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        for a in self.actors() {
            if let Model::LuaScript {
                resource: Some(id), ..
            } = &a.model
                && let Some(data) = self.chunks.get(id)
                && let Ok(chunk) = Chunk::parse(data)
            {
                crate::script::check::strings(&chunk, &mut |s| {
                    out.insert(string_id(s));
                });
            }
        }
        out
    }

    /// Actors in the game now.
    pub fn here(&self) -> usize {
        self.actors().iter().filter(|a| a.here == Here::Yes).count()
    }
}
