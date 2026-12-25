//! A trace of the running game in a file: the messages of its bus with
//! their senders, the variables of the story, the checkpoints and the
//! streams as they came and went. [`Recorder`] asks a [`Client`] for them a
//! few times a second; [`GameTrace`] is what it wrote down. The trace is
//! compared with a run of the logic without the game
//! ([`crate::logic_graph::run::versus`]).
//!
//! The module lists a message of one name at most four times in five
//! seconds and counts the rest, and streams, variables and the checkpoint
//! are looked at every [`Recorder::LOOK`]: their times in the trace are
//! that coarse.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::names::LiveNames;
use super::proto::journal::{EventBody, mask};
use super::proto::{self, WorldFilter};
use super::{Client, LinkResult};
use crate::logic_graph::trace::{TraceEvent, TraceOrigin};
use crate::{Error, Result};

/// `format` of a trace file.
pub const FORMAT: &str = "doctor-toolkit-trace";
/// Version of the format this toolkit writes.
pub const VERSION: u32 = 1;

/// When a stream was in the game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamSpan {
    /// `gf2/cuba/local`.
    pub name: String,
    /// Game time it was first seen at; none — it was there at the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_ms: Option<u64>,
    /// Game time it was first missed at; none — there to the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
}

/// The current checkpoint from a time on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointMark {
    pub time_ms: u64,
    /// `None`: no checkpoint is current.
    pub number: Option<i32>,
}

/// A variable of the story over the trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariableTrack {
    /// `sdbm(lower(name))`, 8 hexadecimal digits.
    pub hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its value when it was first seen.
    pub start: i32,
    /// Later values with the game time they were seen at.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<(u64, i32)>,
}

impl VariableTrack {
    /// The value at a game time.
    pub fn at(&self, time_ms: u64) -> i32 {
        self.changes
            .iter()
            .take_while(|(t, _)| *t <= time_ms)
            .last()
            .map_or(self.start, |(_, v)| *v)
    }
}

/// A line the game printed or an error of its Lua code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceLine {
    pub time_ms: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub error: bool,
}

/// What the game did for a while.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GameTrace {
    pub format: String,
    pub version: u32,
    /// What it is of, for the reader (free text).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The logic it was recorded for (`mission:…`), when one was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Game time of the first and the last look, ms.
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(default)]
    pub streams: Vec<StreamSpan>,
    #[serde(default)]
    pub checkpoints: Vec<CheckpointMark>,
    #[serde(default)]
    pub variables: Vec<VariableTrack>,
    /// GUIDs of the objects whose listener was off at the start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
    /// Events the module did not keep, those it only counted included
    /// (events with a `count` above 1).
    #[serde(default)]
    pub lost: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<TraceLine>,
    pub events: Vec<TraceEvent>,
}

impl GameTrace {
    /// Reads a trace: a file of [`Self::save`], the lines the Live layer of
    /// the graph saves, or a journal of `live log --messages --json`.
    pub fn parse(text: &str) -> Result<Self> {
        let bad = |e: String| Error::InvalidArgument(format!("the trace: {e}"));
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text)
            && value.get("format").and_then(|f| f.as_str()) == Some(FORMAT)
        {
            let version = value
                .get("version")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            if version > u64::from(VERSION) {
                return Err(bad(format!(
                    "written by a newer toolkit (version {version}, this one reads {VERSION})"
                )));
            }
            return serde_json::from_value(value).map_err(|e| bad(e.to_string()));
        }
        let events = match crate::logic_graph::trace::read_jsonl(text) {
            Ok(events) if !events.is_empty() => events,
            _ => crate::logic_graph::run::parse_game_journal(text)?
                .into_iter()
                .enumerate()
                .map(|(i, m)| TraceEvent {
                    seq: i as u64 + 1,
                    time_ms: (m.time.unwrap_or(0.0) * 1000.0).max(0.0) as u64,
                    frame: None,
                    hash: m.hash,
                    name: m.name,
                    sender: m.sender,
                    cause: m.cause,
                    site: None,
                    direct: m.direct,
                    listeners: m.receivers.len() as u32,
                    receivers: m.receivers,
                    count: 1,
                    origin: TraceOrigin::Game,
                })
                .collect(),
        };
        if events.is_empty() {
            return Err(bad("there is no message in it".into()));
        }
        Ok(Self {
            format: FORMAT.into(),
            version: VERSION,
            start_ms: events.first().map_or(0, |e| e.time_ms),
            end_ms: events.last().map_or(0, |e| e.time_ms),
            events,
            ..Self::default()
        })
    }

    /// Reads a trace file.
    pub fn open(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))?;
        Self::parse(&text)
    }

    /// The file of the trace: JSON, one event a line.
    pub fn to_text(&self) -> String {
        let mut head = serde_json::to_value(Self {
            events: Vec::new(),
            ..self.clone()
        })
        .unwrap_or_default();
        if let Some(o) = head.as_object_mut() {
            o.remove("events");
        }
        let mut text = serde_json::to_string_pretty(&head).unwrap_or_default();
        text.truncate(text.trim_end().trim_end_matches('}').trim_end().len());
        text.push_str(",\n  \"events\": [\n");
        for (i, e) in self.events.iter().enumerate() {
            if i > 0 {
                text.push_str(",\n");
            }
            text.push_str("    ");
            text.push_str(&serde_json::to_string(e).unwrap_or_default());
        }
        text.push_str("\n  ]\n}\n");
        text
    }

    /// Writes the trace to a file.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)
                .map_err(|e| Error::InvalidArgument(format!("{}: {e}", dir.display())))?;
        }
        crate::atomic::write(path, self.to_text().as_bytes())
    }

    /// Writes the names of messages and variables into the trace, so that it
    /// reads without the game.
    pub fn name(&mut self, names: &LiveNames) {
        for e in &mut self.events {
            if e.name.is_none() {
                e.name = names.message(e.hash).map(str::to_owned);
            }
        }
        for v in &mut self.variables {
            if v.name.is_none()
                && let Ok(h) = u32::from_str_radix(&v.hash, 16)
            {
                v.name = names.variable(h).map(|n| n.name.clone());
            }
        }
    }

    /// Messages of which nothing is in the trace, not even a count: there
    /// were too many at once.
    pub fn dropped(&self) -> u64 {
        let counted: u64 = self
            .events
            .iter()
            .filter(|e| e.tallied())
            .map(|e| u64::from(e.count))
            .sum();
        self.lost.saturating_sub(counted)
    }

    /// Whether messages may be missing around a game time: the numbers of
    /// the events have a hole there larger than the ticks of a frame make.
    pub fn hole_at(&self, time_ms: u64) -> bool {
        const FRAME_TICKS: u64 = 20;
        if self.dropped() == 0 {
            return false;
        }
        let near = |e: &&TraceEvent| e.time_ms.abs_diff(time_ms) <= 250 && !e.tallied();
        let mut last = None;
        for e in self.events.iter().filter(near) {
            if last.is_some_and(|l: u64| e.seq > l + FRAME_TICKS) {
                return true;
            }
            last = Some(e.seq);
        }
        false
    }

    /// Names of the streams that were in the game at some time.
    pub fn stream_names(&self) -> BTreeSet<&str> {
        self.streams.iter().map(|s| s.name.as_str()).collect()
    }

    /// Seconds from the first look to the last.
    pub fn seconds(&self) -> f64 {
        self.end_ms.saturating_sub(self.start_ms) as f64 / 1000.0
    }
}

/// `gf2\cuba\local.str` as the toolkit writes it: `gf2/cuba/local`.
pub fn stream_name(name: &str) -> String {
    let n = name.replace('\\', "/").to_ascii_lowercase();
    n.strip_suffix(".str").unwrap_or(&n).to_owned()
}

/// Writes down what the game does, look after look.
#[derive(Debug)]
pub struct Recorder {
    trace: GameTrace,
    next: u64,
    started: bool,
    looked: Option<Instant>,
    open: BTreeMap<String, usize>,
    variables: HashMap<u32, usize>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    /// How often streams, variables and the checkpoint are looked at.
    pub const LOOK: Duration = Duration::from_millis(250);

    pub fn new() -> Self {
        Self {
            trace: GameTrace {
                format: FORMAT.into(),
                version: VERSION,
                ..GameTrace::default()
            },
            next: 0,
            started: false,
            looked: None,
            open: BTreeMap::new(),
            variables: HashMap::new(),
        }
    }

    /// The trace so far.
    pub fn trace(&self) -> &GameTrace {
        &self.trace
    }

    /// Ends the recording. Values of variables seen at the end are in it
    /// already.
    pub fn finish(self) -> GameTrace {
        self.trace
    }

    /// Takes the new events and, every [`Self::LOOK`], the state. Call it a
    /// few times a second. Returns how many messages were added.
    pub fn poll(&mut self, client: &mut Client) -> LinkResult<usize> {
        if !self.started {
            // The journal keeps what happened before: the recording starts
            // with the next event.
            let mut after = 0;
            loop {
                let batch = client.events(after, mask::ALL_V8, 500)?;
                after = batch.next.saturating_sub(1);
                if batch.events.len() < 500 {
                    break;
                }
            }
            self.next = after;
            self.start(client)?;
        }
        if self.looked.is_none_or(|t| t.elapsed() >= Self::LOOK) {
            self.looked = Some(Instant::now());
            self.look(client)?;
        }
        let before = self.trace.events.len();
        loop {
            let batch = client.events(self.next, mask::ALL_V8, 500)?;
            self.trace.lost += batch.lost;
            self.next = batch.next.saturating_sub(1);
            for e in &batch.events {
                self.add(e);
            }
            if batch.events.len() < 500 {
                break;
            }
        }
        Ok(self.trace.events.len() - before)
    }

    fn add(&mut self, e: &proto::Event) {
        let time_ms = u64::from(e.sim_time_ms);
        match &e.body {
            EventBody::Output { text, .. } => self.trace.lines.push(TraceLine {
                time_ms,
                text: text.clone(),
                error: false,
            }),
            EventBody::LuaError {
                message, traceback, ..
            } => self.trace.lines.push(TraceLine {
                time_ms,
                text: std::iter::once(message)
                    .chain(traceback)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n"),
                error: true,
            }),
            _ => self.trace.events.extend(TraceEvent::from_live(e)),
        }
        self.trace.end_ms = self.trace.end_ms.max(time_ms);
    }

    fn start(&mut self, client: &mut Client) -> LinkResult<()> {
        self.started = true;
        let time = client.status()?.sim_time_ms.map_or(0, u64::from);
        (self.trace.start_ms, self.trace.end_ms) = (time, time);
        let world = client.world(WorldFilter::default(), proto::world::MAX_WORLD_OBJECTS)?;
        self.trace.off = world
            .objects
            .iter()
            .filter(|o| !o.listening)
            .map(|o| proto::guid_hex(&o.guid))
            .collect();
        self.trace.off.sort();
        self.trace.off.dedup();
        for s in client.streams()? {
            self.begin(stream_name(&s.name), None);
        }
        Ok(())
    }

    fn begin(&mut self, name: String, from_ms: Option<u64>) {
        if self.open.contains_key(&name) {
            return;
        }
        self.open.insert(name.clone(), self.trace.streams.len());
        self.trace.streams.push(StreamSpan {
            name,
            from_ms,
            until_ms: None,
        });
    }

    fn look(&mut self, client: &mut Client) -> LinkResult<()> {
        let time = client
            .status()?
            .sim_time_ms
            .map_or(self.trace.end_ms, u64::from);
        self.trace.end_ms = self.trace.end_ms.max(time);
        let now: BTreeSet<String> = client
            .streams()?
            .iter()
            .map(|s| stream_name(&s.name))
            .collect();
        for name in &now {
            self.begin(name.clone(), Some(time));
        }
        let gone: Vec<String> = self
            .open
            .keys()
            .filter(|n| !now.contains(*n))
            .cloned()
            .collect();
        for name in gone {
            if let Some(i) = self.open.remove(&name) {
                self.trace.streams[i].until_ms = Some(time);
            }
        }
        if !client.has_state() {
            return Ok(());
        }
        let number = client.mission()?.current.map(|c| c.number as i32);
        if self
            .trace
            .checkpoints
            .last()
            .is_none_or(|c| c.number != number)
        {
            self.trace.checkpoints.push(CheckpointMark {
                time_ms: time,
                number,
            });
        }
        let variables = client.variables(Vec::new())?;
        // The time after the answer: a value is there by then.
        let time = client
            .status()?
            .sim_time_ms
            .map_or(time, u64::from)
            .max(time);
        for v in variables {
            let hash = if v.name_hash != 0 {
                v.name_hash
            } else {
                v.hash
            };
            match self.variables.get(&hash) {
                Some(&i) => {
                    let track = &mut self.trace.variables[i];
                    let last = track.changes.last().map_or(track.start, |(_, v)| *v);
                    if last != v.value {
                        track.changes.push((time, v.value));
                    }
                }
                None => {
                    self.variables.insert(hash, self.trace.variables.len());
                    self.trace.variables.push(VariableTrack {
                        hash: format!("{hash:08x}"),
                        name: None,
                        start: v.value,
                        changes: Vec::new(),
                    });
                }
            }
        }
        Ok(())
    }
}
