//! A trace of the running game set against the run of the logic.
//!
//! The run is walked along the trace. What the run cannot know — messages
//! of the game code, of objects outside the scope, of skipped objects, of
//! volumes the player entered, of scripts — is taken from the trace and
//! given to the run at its time; what a played object sends must come out
//! of the run by itself. A message only one side has is a difference. The
//! run is then put right (it gets the message the game sent), so that one
//! mistake is told once: what still follows from it is marked as such.
//!
//! See `docs/logic-graph.md` §9.8.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;

use crate::hash::string_id;
use crate::live::record::{GameTrace, Recorder, stream_name};
use crate::logic_graph::trace::{TraceEvent, TraceOrigin};
use crate::resource::simgroup::Guid;

use super::model::{Model, Msg, POST_SPAWN, STREAMS_LOADED, Switch};
use super::{Entry, Here, Pending, Run, RunInput, RunOptions, Until, What, Who, Work, hex};

/// Seconds a message may come earlier or later in the run than in the game.
pub const TOLERANCE: f64 = 0.35;
/// Address of the call that sends the messages of the delay queue.
const DELAY_QUEUE: u32 = 0x0044_088c;
const MAX_STEPS: usize = 200_000;

/// Where a message the run was given comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// The game code.
    Engine,
    /// The live link.
    Link,
    /// An object outside the scope.
    Outside,
    /// A skipped object of the scope.
    Skipped,
    /// A volume of the scope: the player (or somebody) entered it.
    Volume,
    /// A Lua script.
    Script,
    /// A choice of `TriggerRandom`, or the owner of a building the run does
    /// not know.
    Unknown,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Link => "link",
            Self::Outside => "outside",
            Self::Skipped => "skipped",
            Self::Volume => "volume",
            Self::Script => "script",
            Self::Unknown => "unknown",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Engine => "the game code",
            Self::Link => "the live link",
            Self::Outside => "an object outside the scope",
            Self::Skipped => "a skipped object",
            Self::Volume => "a volume that was entered",
            Self::Script => "a script",
            Self::Unknown => "a choice the run cannot know",
        }
    }
}

/// A message of the trace the run was given.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Given {
    /// Seconds from the start of the trace.
    pub time: f64,
    pub message: String,
    pub origin: Origin,
    /// The object that sent it in the game, when the trace says so.
    pub from: Option<String>,
}

/// What differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceKind {
    /// The run sends it, the game did not.
    OnlyRun,
    /// The game sent it, the run does not.
    OnlyGame,
    /// An object gets it in the run and did not in the game.
    HeardInRun,
    /// An object got it in the game and does not in the run.
    HeardInGame,
    /// A variable has another value.
    Variable,
}

impl DifferenceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::OnlyRun => "only_run",
            Self::OnlyGame => "only_game",
            Self::HeardInRun => "heard_in_run",
            Self::HeardInGame => "heard_in_game",
            Self::Variable => "variable",
        }
    }
}

/// One difference between the run and the game.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Difference {
    pub kind: DifferenceKind,
    /// Seconds from the start of the trace.
    pub time: f64,
    /// The message, or the variable.
    pub what: String,
    /// `sdbm(lower(message))`, 8 hexadecimal digits.
    pub hash: String,
    /// The object that sends it, or gets it; the one that writes the
    /// variable.
    pub object: Option<String>,
    pub guid: Option<String>,
    pub class: Option<String>,
    /// Index of the object in [`Run::actors`].
    pub actor: Option<usize>,
    /// Entry of the journal of the run, when it is there.
    pub entry: Option<u64>,
    /// Values of a variable: in the run and in the game.
    pub values: Option<(i32, i32)>,
    /// It follows from an earlier difference.
    pub follows: bool,
    /// The object was in the game before the trace began: what it did
    /// before is not in the trace.
    pub before: bool,
    /// The module dropped messages at that moment: the game may have sent
    /// this one all the same.
    pub unsure: bool,
}

impl Difference {
    /// One line of text.
    pub fn text(&self) -> String {
        let of = self
            .object
            .as_ref()
            .map(|o| format!(" of {o}"))
            .unwrap_or_default();
        let mut t = format!("{:>9.3}  ", self.time);
        t += &match self.kind {
            DifferenceKind::OnlyRun => {
                format!("only in the run: {}{of}", self.what)
            }
            DifferenceKind::OnlyGame => {
                format!("only in the game: {}{of}", self.what)
            }
            DifferenceKind::HeardInRun => format!(
                "{} gets {} in the run, not in the game",
                self.object.as_deref().unwrap_or("?"),
                self.what
            ),
            DifferenceKind::HeardInGame => format!(
                "{} got {} in the game, not in the run",
                self.object.as_deref().unwrap_or("?"),
                self.what
            ),
            DifferenceKind::Variable => {
                let (run, game) = self.values.unwrap_or_default();
                format!(
                    "variable {}: {run} in the run, {game} in the game",
                    self.what
                )
            }
        };
        if self.follows {
            t += " (follows from an earlier one)";
        }
        if self.unsure {
            t += " (messages were dropped at that moment: it may have been among them)";
        }
        if self.before {
            t += " (the object was there before the trace: what it did then is not known)";
        }
        t
    }
}

/// The result of the comparison.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Versus {
    /// Seconds of game time compared.
    pub seconds: f64,
    /// Messages of the trace.
    pub messages: usize,
    /// Of them, those nothing of the scope sends or hears.
    pub noise: usize,
    /// Messages of played objects both sides have.
    pub matched: usize,
    /// The worst difference of their times, seconds.
    pub drift: f64,
    /// Pairs that came in another order at one moment.
    pub swapped: usize,
    /// What the run was given from the trace.
    pub given: Vec<Given>,
    /// Differences by time; the first that follows from none is the place
    /// to look at.
    pub differences: Vec<Difference>,
    /// Index of that first one.
    pub first: Option<usize>,
    /// Changes of variables both sides have.
    pub variables: usize,
    /// Messages the module only counted (too many a second): a difference
    /// about them is not told.
    pub folded: Vec<String>,
    /// Streams of the scope that were never loaded during the trace.
    pub not_loaded: Vec<String>,
    /// Messages the module dropped without a trace: too many at once.
    pub dropped: u64,
    /// Errors of the game's Lua code during the trace.
    pub lua_errors: Vec<String>,
}

impl Versus {
    /// Differences that follow from no earlier one and are certain.
    pub fn own(&self) -> impl Iterator<Item = &Difference> {
        self.differences.iter().filter(|d| !d.follows && !d.unsure)
    }

    /// The summary in one line.
    pub fn line(&self) -> String {
        format!(
            "{} message(s) of played objects agree, {} difference(s){}; {} given to the run from \
             the trace, {} of {} left out as not of this logic",
            self.matched,
            self.own().count(),
            match self.differences.len() - self.own().count() {
                0 => String::new(),
                n => format!(" and {n} that follow from them or are not certain"),
            },
            self.given.len(),
            self.noise,
            self.messages
        )
    }

    /// The whole result as text, a line each.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![self.line()];
        out.push(format!(
            "{:.1} s of game time; worst difference of times {:.3} s; {} change(s) of variables agree{}",
            self.seconds,
            self.drift,
            self.variables,
            if self.swapped > 0 {
                format!("; {} pair(s) in another order", self.swapped)
            } else {
                String::new()
            }
        ));
        match self.first {
            Some(n) => out.push(format!(
                "first difference: {}",
                self.differences[n].text().trim_start()
            )),
            None => out.push("the run goes as the game did".into()),
        }
        if self.differences.len() > 1 {
            out.push("differences:".into());
            out.extend(self.differences.iter().map(|d| format!("  {}", d.text())));
        }
        if !self.given.is_empty() {
            out.push("given to the run from the trace:".into());
            for g in &self.given {
                out.push(format!(
                    "  {:>9.3}  {} — {}{}",
                    g.time,
                    g.message,
                    g.origin.text(),
                    g.from
                        .as_ref()
                        .map(|f| format!(" ({f})"))
                        .unwrap_or_default()
                ));
            }
        }
        if !self.folded.is_empty() {
            out.push(format!(
                "sent too often to be listed one by one, not compared: {}",
                self.folded.join(", ")
            ));
        }
        if !self.not_loaded.is_empty() {
            out.push(format!(
                "streams of the scope that were not loaded: {}",
                super::coverage::short(&self.not_loaded)
            ));
        }
        if self.dropped > 0 {
            out.push(format!(
                "{} message(s) are in the trace not even as a count: the module drops them when \
                 too many come at once",
                self.dropped
            ));
        }
        for e in &self.lua_errors {
            out.push(format!("Lua error in the game: {e}"));
        }
        out
    }
}

/// A message the run sent and the trace has not shown yet.
#[derive(Debug, Clone)]
struct Open {
    /// Index in the journal.
    entry: usize,
    time: f64,
    hash: u32,
    actor: usize,
}

struct Walk<'a> {
    run: Run,
    trace: &'a GameTrace,
    out: Versus,
    /// Journal entries looked at.
    seen: usize,
    open: Vec<Open>,
    /// Journal entries (numbers) only the run has, with what follows.
    wrong: HashSet<u64>,
    by_guid: HashMap<String, Vec<usize>>,
    /// Actors that were there when the trace began.
    before: HashSet<usize>,
    folded: BTreeMap<u32, Vec<f64>>,
    /// Hashes of variables objects of the scope write.
    written: HashMap<u32, usize>,
    last_matched: (u64, u64),
}

/// Walks the run of `input` along the trace. Returns what differs and the
/// run with its journal.
pub fn versus(input: RunInput, trace: &GameTrace) -> (Versus, Run) {
    let entries = input.entries.clone();
    let run = Run::new(
        input,
        RunOptions {
            lua: false,
            streams_at_once: false,
            rolls: false,
            ..RunOptions::default()
        },
    );
    let mut by_guid: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, a) in run.actors().iter().enumerate() {
        by_guid.entry(a.guid.to_string()).or_default().push(i);
    }
    let mut w = Walk {
        run,
        trace,
        out: Versus {
            seconds: trace.seconds(),
            dropped: trace.dropped(),
            ..Versus::default()
        },
        seen: 0,
        open: Vec::new(),
        wrong: HashSet::new(),
        by_guid,
        before: HashSet::new(),
        folded: BTreeMap::new(),
        written: HashMap::new(),
        last_matched: (0, 0),
    };
    w.start(&entries);
    w.walk(&entries);
    w.end(&entries);
    (w.out, w.run)
}

impl Walk<'_> {
    fn time(&self, ms: u64) -> f64 {
        ms.saturating_sub(self.trace.start_ms) as f64 / 1000.0
    }

    /// The state the trace begins with.
    fn start(&mut self, entries: &HashMap<u32, u32>) {
        for v in &self.trace.variables {
            if let Ok(h) = u32::from_str_radix(&v.hash, 16) {
                let h = entries.get(&h).copied().unwrap_or(h);
                self.run.start_variable(h, v.start);
            }
        }
        if self.trace.streams.is_empty() {
            let all: Vec<usize> = (0..self.run.actors.len()).collect();
            self.run.settle(&all);
            self.before.extend(all);
        } else {
            self.run.unload_all();
            for s in self.trace.streams.iter().filter(|s| s.from_ms.is_none()) {
                let found = self.run.of_stream(&s.name);
                self.run.settle(&found);
                self.before.extend(found);
            }
            let there = self.trace.stream_names();
            let mut missing = BTreeSet::new();
            for a in &self.run.actors {
                let name = stream_name(&a.stream);
                if !there.contains(name.as_str()) {
                    missing.insert(name);
                }
            }
            self.out.not_loaded = missing.into_iter().collect();
        }
        for g in &self.trace.off {
            for &i in self.by_guid.get(g).into_iter().flatten() {
                if self.run.actors[i].here == Here::Yes {
                    self.run.actors[i].here = Here::Removed;
                }
            }
        }
        if let Some(n) = self.trace.checkpoints.first().and_then(|c| c.number) {
            self.run.checkpoint = Some(n);
            self.run.checkpoint_actor =
                self.run.actors.iter().position(
                    |a| matches!(a.model, Model::Checkpoint { number, .. } if number == n),
                );
        }
        for (i, a) in self.run.actors.iter().enumerate() {
            if let Model::VariableOperator {
                variable: Some(h), ..
            } = &a.model
            {
                self.written.insert(*h, i);
            }
        }
        for e in self.trace.events.iter().filter(|e| e.tallied()) {
            let t = self.time(e.time_ms);
            self.folded.entry(e.hash).or_default().push(t);
        }
        self.out.lua_errors = self
            .trace
            .lines
            .iter()
            .filter(|l| l.error)
            .map(|l| l.text.clone())
            .collect();
    }

    /// Everything the trace tells, in the order of time.
    fn walk(&mut self, entries: &HashMap<u32, u32>) {
        enum At<'a> {
            Load(&'a str),
            Unload(&'a str),
            Event(&'a TraceEvent, usize),
            Variable(u32, i32),
        }
        let trace = self.trace;
        let look = Recorder::LOOK.as_secs_f64();
        let mut all: Vec<(f64, u8, At<'_>)> = Vec::new();
        for s in &trace.streams {
            if let Some(t) = s.from_ms {
                // Seen up to a look later than it was there.
                all.push(((self.time(t) - look).max(0.0), 0, At::Load(&s.name)));
            }
            if let Some(t) = s.until_ms {
                all.push((self.time(t), 3, At::Unload(&s.name)));
            }
        }
        for (i, e) in trace.events.iter().enumerate() {
            all.push((self.time(e.time_ms), 1, At::Event(e, i)));
        }
        for v in &trace.variables {
            if let Ok(h) = u32::from_str_radix(&v.hash, 16) {
                let h = entries.get(&h).copied().unwrap_or(h);
                // The look comes after the change: the run is asked once it
                // is past it too.
                let late = if self.written.contains_key(&h) {
                    TOLERANCE
                } else {
                    0.0
                };
                for (t, value) in &v.changes {
                    all.push((self.time(*t) + late, 2, At::Variable(h, *value)));
                }
            }
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (t, _, what) in all {
            match what {
                At::Load(name) => {
                    self.advance(t);
                    self.load(name);
                }
                At::Unload(name) => {
                    self.advance(t);
                    self.run.schedule(t, super::Input::Unload(name.to_owned()));
                    self.advance(t);
                }
                At::Event(e, i) => self.event(t, e, i),
                At::Variable(h, value) => {
                    self.advance(t);
                    self.variable(t, h, value);
                }
            }
        }
    }

    /// Lets the run go to `t` and takes note of what it sent.
    fn advance(&mut self, t: f64) {
        self.run.run(Until::Time(t.max(self.run.time)), MAX_STEPS);
        self.note();
        let old = self.run.time - TOLERANCE;
        self.expire(old);
    }

    /// New messages of the run.
    fn note(&mut self) {
        for (n, e) in self.run.journal.iter().enumerate().skip(self.seen) {
            if let What::Send {
                from, hash, cause, ..
            } = &e.what
            {
                if cause.is_some_and(|c| self.wrong.contains(&c)) {
                    self.wrong.insert(e.seq);
                }
                if from.kind == "object"
                    && let Some(actor) = from.actor
                    && let Ok(hash) = u32::from_str_radix(hash, 16)
                    && !from.label.is_empty()
                {
                    self.open.push(Open {
                        entry: n,
                        time: e.time,
                        hash,
                        actor,
                    });
                }
            }
        }
        self.seen = self.run.journal.len();
    }

    /// Messages of the run the game should have shown by `t`.
    fn expire(&mut self, t: f64) {
        let (late, open) = std::mem::take(&mut self.open)
            .into_iter()
            .partition::<Vec<Open>, _>(|o| o.time < t);
        self.open = open;
        for o in late {
            self.only_run(&o);
        }
    }

    fn only_run(&mut self, o: &Open) {
        if self.is_folded(o.hash, o.time) {
            return;
        }
        let e: &Entry = &self.run.journal[o.entry];
        let (seq, follows, what) = match &e.what {
            What::Send { cause, message, .. } => (
                e.seq,
                cause.is_some_and(|c| self.wrong.contains(&c)),
                message.clone(),
            ),
            _ => return,
        };
        self.wrong.insert(seq);
        // What it caused already is in the journal.
        for e in &self.run.journal[o.entry + 1..] {
            if let What::Send { cause: Some(c), .. } = &e.what
                && self.wrong.contains(c)
            {
                self.wrong.insert(e.seq);
            }
        }
        let d = self.difference(DifferenceKind::OnlyRun, o.time, what, o.hash, Some(o.actor));
        self.out.differences.push(Difference {
            entry: Some(seq),
            follows,
            unsure: self
                .trace
                .hole_at(self.trace.start_ms + (o.time * 1000.0) as u64),
            ..d
        });
    }

    fn is_folded(&self, hash: u32, time: f64) -> bool {
        // The counts of a window come at its end, up to five seconds later.
        self.folded
            .get(&hash)
            .is_some_and(|l| l.iter().any(|t| *t >= time - 1.0 && *t <= time + 7.0))
    }

    fn difference(
        &self,
        kind: DifferenceKind,
        time: f64,
        what: String,
        hash: u32,
        actor: Option<usize>,
    ) -> Difference {
        let a = actor.map(|i| &self.run.actors[i]);
        Difference {
            kind,
            time,
            what,
            hash: hex(hash),
            object: a.map(super::Actor::label),
            guid: a.map(|a| a.guid.to_string()),
            class: a.map(|a| a.class.clone()),
            actor,
            entry: None,
            values: None,
            follows: false,
            unsure: false,
            before: actor
                .is_some_and(|i| self.before.contains(&i) && has_state(&self.run.actors[i].model)),
        }
    }

    /// A stream came into the game.
    fn load(&mut self, name: &str) {
        let found = self.run.of_stream(name);
        if found.is_empty()
            || found
                .iter()
                .all(|&i| self.run.actors[i].here != Here::NotLoaded)
        {
            return;
        }
        self.run
            .schedule(self.run.time, super::Input::Stream(name.to_owned()));
        self.settle();
    }

    /// Does everything that is due now.
    fn settle(&mut self) {
        let now = self.run.time;
        self.run.run(Until::Time(now), MAX_STEPS);
        self.note();
    }

    /// Gives a message to the run.
    fn give(&mut self, from: Who, msg: Msg, target: Option<Guid>) -> u64 {
        self.run.stack.push(Work::Send {
            from,
            msg,
            target,
            depth: 0,
            cause: None,
        });
        // The entry of the send comes first.
        let seq = self.run.journal.len() as u64 + 1;
        // It is no message of the run's own.
        let n = self.run.journal.len();
        self.settle();
        self.open.retain(|o| o.entry != n);
        seq
    }

    fn sender(&self, e: &TraceEvent) -> Option<usize> {
        let found = self.by_guid.get(e.sender.as_ref()?)?;
        found
            .iter()
            .copied()
            .find(|&i| self.run.actors[i].here == Here::Yes)
            .or_else(|| found.first().copied())
    }

    fn event(&mut self, t: f64, e: &TraceEvent, index: usize) {
        if e.tallied() {
            self.out.messages += e.count as usize;
            if self.run.names.contains_key(&e.hash) {
                let name = self.name(e);
                if !self.out.folded.contains(&name) {
                    self.out.folded.push(name);
                }
            } else {
                self.out.noise += e.count as usize;
            }
            return;
        }
        self.out.messages += 1;
        if e.hash == string_id(POST_SPAWN) {
            // Each object gets its own when it is made: the run makes them
            // with their stream.
            self.out.noise += 1;
            return;
        }
        let sender = self.sender(e);
        let heard = self.run.listeners.contains_key(&e.hash);
        // Every message a played object may send counts, heard or not.
        let own = sender.is_some_and(|i| compared(&self.run.actors[i].model))
            || self
                .run
                .actors
                .iter()
                .any(|a| compared(&a.model) && a.sends.iter().any(|(m, _)| m.hash == e.hash));
        if !heard && !own {
            self.out.noise += 1;
            return;
        }
        self.advance(t);
        // Objects of the trace that the looks at the streams had not shown.
        let late: BTreeSet<String> = e
            .receivers
            .iter()
            .chain(&e.sender)
            .filter_map(|g| self.by_guid.get(g))
            .flatten()
            .filter(|&&i| self.run.actors[i].here == Here::NotLoaded)
            .map(|&i| self.run.actors[i].stream.clone())
            .collect();
        for s in late {
            self.load(&s);
        }
        let name = self.name(e);
        let msg = Msg {
            name: name.clone(),
            hash: e.hash,
        };
        let queued = e.site == Some(DELAY_QUEUE) || (sender.is_none() && e.site.is_none());
        let link = e.origin == TraceOrigin::Link && e.cause.is_none() && sender.is_none();
        let played = !link
            && match sender {
                Some(i) => self.plays(i, e.hash),
                // The queue does not say whose message it was.
                None => queued && self.delayed(e.hash),
            };
        if played {
            let entry = self.find(t, e.hash, sender);
            if let Some((n, time)) = entry {
                self.matched(t, e, n, time);
                return;
            }
            let d = self.difference(DifferenceKind::OnlyGame, t, name, e.hash, sender);
            self.out.differences.push(d);
            // Put right: the run gets what the game sent.
            let from = sender.map_or_else(Who::engine, |i| self.run.actors[i].who(i));
            self.give(from, msg, None);
            return;
        }
        let origin = match sender {
            _ if link => Origin::Link,
            None => Origin::Engine,
            Some(i) => match &self.run.actors[i].model {
                Model::BlackBox => Origin::Skipped,
                Model::Trigger { .. } => Origin::Volume,
                Model::LuaScript { .. } => Origin::Script,
                _ => Origin::Unknown,
            },
        };
        let origin = if origin == Origin::Engine && e.sender.is_some() {
            Origin::Outside
        } else {
            origin
        };
        if let Some(i) = sender {
            self.sent_in_game(t, i, e, &name);
        }
        let target = if e.direct {
            e.receivers
                .first()
                .and_then(|g| crate::live::proto::parse_guid(g))
                .map(Guid)
        } else {
            None
        };
        if e.hash == string_id(STREAMS_LOADED) {
            self.before_streams(index, target);
        }
        if !heard {
            return;
        }
        self.out.given.push(Given {
            time: t,
            message: name,
            origin,
            from: sender
                .map(|i| self.run.actors[i].label())
                .or_else(|| e.sender.clone()),
        });
        let from = match sender {
            Some(i) => self.run.actors[i].who(i),
            None => Who::input(),
        };
        let seq = self.give(from, msg, target);
        self.receivers(t, e, seq);
    }

    /// A checkpoint is told that its streams are there: whether it starts
    /// or starts again shows in what it sends next.
    fn before_streams(&mut self, index: usize, target: Option<Guid>) {
        let again = string_id("iMsgNewCheckpointRestarted");
        let mine = target.map(|g| g.to_string());
        let now = self.trace.events[index].time_ms;
        let restarted = self.trace.events[index + 1..]
            .iter()
            .take_while(|e| e.time_ms <= now + 100)
            .any(|e| e.hash == again && (mine.is_none() || e.sender == mine));
        if restarted {
            // The player was moved: the queue of delays was emptied.
            self.run.forget_delayed();
        }
        // The checkpoint that starts now asked for its streams: after a
        // failure the game does it by itself, and the message that loads it
        // may be missing in the trace.
        let loaded = string_id("iMsgNewCheckpointLoaded");
        let starts: Vec<String> = self.trace.events[index + 1..]
            .iter()
            .take_while(|e| e.time_ms <= now + 100)
            .filter(|e| e.hash == loaded)
            .filter_map(|e| e.sender.clone())
            .collect();
        for (i, a) in self.run.actors.iter_mut().enumerate() {
            if !starts.contains(&a.guid.to_string()) {
                continue;
            }
            if let Model::Checkpoint {
                restarting,
                waiting,
                number,
                ..
            } = &mut a.model
            {
                *restarting = restarted;
                *waiting = true;
                self.run.checkpoint = Some(*number);
                self.run.checkpoint_actor = Some(i);
            }
        }
    }

    /// The name of a message of the trace.
    fn name(&self, e: &TraceEvent) -> String {
        self.run
            .message_name(e.hash)
            .map(str::to_owned)
            .or_else(|| e.name.clone())
            .or_else(|| {
                crate::logic_graph::LogicSchema::gf2()
                    .engine_message(e.hash)
                    .map(|m| m.to_owned())
            })
            .unwrap_or_else(|| hex(e.hash))
    }

    /// Whether the run itself must send what actor `i` sent in the game.
    fn plays(&self, i: usize, hash: u32) -> bool {
        let a = &self.run.actors[i];
        match &a.model {
            Model::TestOwnership { building, .. } => self.run.owner(*building).is_some(),
            // Messages the class sends by itself, not by an attribute, are
            // the game's (`iMsgHandleStimulus` of a relay…).
            m => compared(m) && (a.sends.iter().any(|(m, _)| m.hash == hash) || engine_of(m, hash)),
        }
    }

    /// Whether a played object may have put this message into the queue.
    fn delayed(&self, hash: u32) -> bool {
        self.run.actors.iter().any(|a| {
            compared(&a.model)
                && !matches!(a.model, Model::TestOwnership { .. })
                // Its stream may be gone: the queue sends all the same.
                && a.sends.iter().any(|(m, _)| m.hash == hash)
        })
    }

    /// The message of the run for one of the game: sent already, or waiting
    /// in the queue and due soon — then it is sent now.
    fn find(&mut self, t: f64, hash: u32, sender: Option<usize>) -> Option<(usize, f64)> {
        let fits = |o: &Open| {
            o.hash == hash && sender.is_none_or(|i| o.actor == i) && (o.time - t).abs() <= TOLERANCE
        };
        if let Some(n) = self.open.iter().position(fits) {
            let o = self.open.remove(n);
            return Some((o.entry, o.time));
        }
        let key = self
            .run
            .pending
            .iter()
            .take_while(|(_, (due, _))| *due <= t + TOLERANCE)
            .find(|(_, (_, p))| match p {
                Pending::Send { msg, from, .. } => {
                    msg.hash == hash
                        && sender.is_none_or(|i| from.actor == Some(i))
                        && from.kind == "object"
                }
                Pending::Expire { actor, .. } => sender == Some(*actor),
                Pending::Input(_) => false,
            })
            .map(|(k, (due, _))| (*k, *due));
        let (key, due) = key?;
        let (_, p) = self.run.pending.remove(&key).expect("just seen");
        let now = self.run.time;
        self.run.push_pending(now, p);
        self.settle();
        let n = self
            .open
            .iter()
            .position(|o| o.hash == hash && sender.is_none_or(|i| o.actor == i))?;
        let o = self.open.remove(n);
        Some((o.entry, due))
    }

    fn matched(&mut self, t: f64, e: &TraceEvent, entry: usize, time: f64) {
        self.out.matched += 1;
        self.out.drift = self.out.drift.max((time - t).abs());
        let seq = self.run.journal[entry].seq;
        if self.last_matched.0 == e.time_ms && self.last_matched.1 > seq {
            self.out.swapped += 1;
        }
        self.last_matched = (e.time_ms, seq);
        self.receivers(t, e, seq);
    }

    /// Who got a message on each side, of the objects of the run.
    fn receivers(&mut self, t: f64, e: &TraceEvent, seq: u64) {
        let Some(What::Send { to, .. }) = self
            .run
            .journal
            .get(seq as usize - 1)
            .map(|x| x.what.clone())
        else {
            return;
        };
        let run: BTreeSet<usize> = to.iter().filter_map(|w| w.actor).collect();
        let game: BTreeSet<usize> = e
            .receivers
            .iter()
            .filter_map(|g| self.by_guid.get(g))
            .flat_map(|l| {
                // One GUID, several objects: those the run called.
                let called: Vec<usize> = l.iter().copied().filter(|i| run.contains(i)).collect();
                if called.is_empty() { l.clone() } else { called }
            })
            .collect();
        let name = self.name(e);
        // The module lists the first receivers only.
        let whole = e.listeners as usize <= e.receivers.len();
        let mut found = Vec::new();
        if whole {
            for &i in run.difference(&game) {
                if self.run.actors[i].model.used_up() {
                    // Used up: the run names it only to say so.
                    continue;
                }
                found.push((DifferenceKind::HeardInRun, i));
            }
        }
        for &i in game.difference(&run) {
            found.push((DifferenceKind::HeardInGame, i));
        }
        for (kind, i) in found {
            // A skipped object is told about once: its state is not played.
            let again = self
                .out
                .differences
                .iter()
                .any(|d| d.kind == kind && d.actor == Some(i) && d.what == name);
            if !again {
                let mut d = self.difference(kind, t, name.clone(), e.hash, Some(i));
                d.entry = Some(seq);
                self.out.differences.push(d);
            }
        }
    }

    /// A message of an object that is not compared tells its state.
    fn sent_in_game(&mut self, t: f64, i: usize, e: &TraceEvent, name: &str) {
        let mut off = false;
        let mut owner = None;
        match &mut self.run.actors[i].model {
            Model::Trigger {
                switch, remaining, ..
            } => {
                off = *switch == Switch::Off;
                *switch = Switch::On;
                if let Some(left) = remaining {
                    *left = left.saturating_sub(1);
                    if *left == 0 {
                        *switch = Switch::Off;
                    }
                }
            }
            Model::TestOwnership {
                building,
                family,
                on_true,
                ..
            } if on_true.as_ref().is_some_and(|m| m.hash == e.hash) => {
                owner = Some((*building, *family));
            }
            _ => {}
        }
        if let Some((building, family)) = owner {
            self.run.owners.insert(building, family);
        }
        if off {
            // The run has it switched off.
            let d = self.difference(
                DifferenceKind::OnlyGame,
                t,
                name.to_owned(),
                e.hash,
                Some(i),
            );
            self.out.differences.push(d);
        }
    }

    /// A variable was seen with a new value.
    fn variable(&mut self, t: f64, hash: u32, value: i32) {
        let now = self.run.variable(hash).unwrap_or(0);
        if now == value {
            self.out.variables += usize::from(self.written.contains_key(&hash));
            return;
        }
        if let Some(&actor) = self.written.get(&hash) {
            // The looks are apart: the run may have gone past this value.
            let passed = self.run.journal.iter().rev().any(|e| {
                e.time >= t - 2.0 * (Recorder::LOOK.as_secs_f64() + TOLERANCE)
                    && matches!(&e.what, What::Variable { hash: h, value: v, old, .. }
                        if *h == hex(hash) && (*v == value || *old == value))
            });
            if passed {
                self.out.variables += 1;
                return;
            }
            let name = self
                .run
                .variable_name(hash)
                .map_or_else(|| hex(hash), str::to_owned);
            let d = self.difference(DifferenceKind::Variable, t, name, hash, Some(actor));
            self.out.differences.push(Difference {
                values: Some((now, value)),
                ..d
            });
        }
        // Somebody else wrote it, or it is put right; those who watch it are
        // told.
        self.run.start_variable(hash, value);
        self.run.stack.push(Work::VariableChanged {
            hash,
            depth: 0,
            cause: None,
        });
        self.settle();
    }

    fn end(&mut self, entries: &HashMap<u32, u32>) {
        let end = self.time(self.trace.end_ms);
        self.advance(end);
        // Nothing the run sent in the last moments is missing yet.
        self.open.clear();
        let last: BTreeMap<u32, i32> = self
            .trace
            .variables
            .iter()
            .filter_map(|v| {
                let h = u32::from_str_radix(&v.hash, 16).ok()?;
                Some((entries.get(&h).copied().unwrap_or(h), v.at(u64::MAX)))
            })
            .collect();
        let written: Vec<(u32, usize)> = self.written.iter().map(|(h, a)| (*h, *a)).collect();
        for (h, actor) in written {
            let (Some(&game), Some(run)) = (last.get(&h), self.run.variable(h)) else {
                continue;
            };
            // The time the run gave it the value the game does not have.
            let at = self.run.journal.iter().rev().find_map(|e| {
                matches!(&e.what, What::Variable { hash, .. } if *hash == hex(h))
                    .then_some((e.time, e.seq))
            });
            if game == run || at.is_none_or(|(t, _)| t > end - 2.0 * TOLERANCE) {
                continue;
            }
            let name = self
                .run
                .variable_name(h)
                .map_or_else(|| hex(h), str::to_owned);
            let (time, entry) = at.unwrap_or_default();
            let d = self.difference(DifferenceKind::Variable, time, name, h, Some(actor));
            self.out.differences.push(Difference {
                values: Some((run, game)),
                entry: Some(entry),
                ..d
            });
        }
        self.out
            .differences
            .sort_by(|a, b| a.time.total_cmp(&b.time).then(a.entry.cmp(&b.entry)));
        self.out.first = self
            .out
            .differences
            .iter()
            .position(|d| !d.follows && !d.unsure);
    }
}

/// Whether the messages of a class are compared: a played class whose
/// choices do not depend on what the run cannot know.
fn compared(m: &Model) -> bool {
    !matches!(
        m,
        Model::BlackBox
            | Model::LuaScript { .. }
            | Model::Trigger { .. }
            | Model::TriggerRandom { .. }
    )
}

/// Whether a played class sends the engine message `hash` itself.
fn engine_of(m: &Model, hash: u32) -> bool {
    let is = |names: &[&str]| names.iter().any(|n| string_id(n) == hash);
    match m {
        Model::Checkpoint { .. } => is(&[
            "iMsgNewCheckpointLoaded",
            "iMsgNewCheckpointStarted",
            "iMsgNewCheckpointRestarted",
        ]),
        Model::CheckpointFailure { .. } => is(&["iMsgCheckpointFailed"]),
        _ => false,
    }
}

/// Whether an object remembers something between messages.
fn has_state(m: &Model) -> bool {
    match m {
        Model::MultiManager {
            remaining,
            sequential,
            ..
        } => *remaining >= 0 || *sequential,
        Model::AndGate { .. }
        | Model::OrGate { .. }
        | Model::VariableWatcher { .. }
        | Model::MissionTimer { .. }
        | Model::Trigger { .. } => true,
        _ => false,
    }
}
