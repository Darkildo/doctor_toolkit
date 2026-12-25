//! The state of the running game as a [`Run`]: which streams are loaded,
//! the variables, the checkpoint, the goal on the screen and what the
//! logic objects hold in memory — so that [`super::why`] tells what the
//! mission of the game waits for now.
//!
//! What the game does not tell: messages in its delay queue (their time is
//! not read), the owners of buildings, and how often a message was sent
//! before the journal of the module begins.

use std::collections::HashMap;

use super::model::{Model, Switch, TimerState};
use super::{Here, Run, RunInput, RunOptions, What, Who, hex};
use crate::live::proto::journal::{EventBody, mask};
use crate::live::proto::{self, WorldFilter};
use crate::live::record::stream_name;
use crate::live::{Client, LinkResult};

/// The bytes read of every object: from here …
const FROM: u16 = 0x40;
/// … this many (the farthest field is the counter of `TriggerBase`,
/// `+0x1F8`).
const LEN: u16 = 0x1C0;
/// The hash of the text of the goal on the screen is at `+0x28` of the
/// object this address points to (`docs/analysis/story.md` §6.1).
const CURRENT_GOAL: (u32, u32) = (0x0112_9938, 0x28);

/// Bytes of an object in the game, fields by their offset in the object.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn take<const N: usize>(&self, offset: usize) -> Option<[u8; N]> {
        let at = offset.checked_sub(usize::from(FROM))?;
        self.0.get(at..at + N)?.try_into().ok()
    }
    fn u8(&self, offset: usize) -> Option<u8> {
        self.take::<1>(offset).map(|b| b[0])
    }
    fn u16(&self, offset: usize) -> Option<u16> {
        self.take(offset).map(u16::from_le_bytes)
    }
    fn u32(&self, offset: usize) -> Option<u32> {
        self.take(offset).map(u32::from_le_bytes)
    }
}

/// Reads the state of the running game into a run of `input`. The run is
/// not meant to be played on: the game goes on without it.
pub fn of_game(input: RunInput, client: &mut Client) -> LinkResult<Run> {
    let entries = input.entries.clone();
    let mut run = Run::new(
        input,
        RunOptions {
            lua: false,
            streams_at_once: false,
            rolls: false,
            ..RunOptions::default()
        },
    );
    let now = client.status()?.sim_time_ms.unwrap_or(0);
    run.time = f64::from(now) / 1000.0;
    for v in client.variables(Vec::new())? {
        let h = if v.name_hash != 0 {
            v.name_hash
        } else {
            v.hash
        };
        run.start_variable(entries.get(&h).copied().unwrap_or(h), v.value);
    }
    run.unload_all();
    for s in client.streams()? {
        run.loaded_before(&stream_name(&s.name));
    }
    let guids: Vec<proto::Guid> = run
        .actors
        .iter()
        .filter(|a| a.here == Here::Yes)
        .filter_map(|a| proto::parse_guid(&a.guid.to_string()))
        .collect();
    let mut found = HashMap::new();
    for part in guids.chunks(1024) {
        let world = client.world(
            WorldFilter {
                guids: part.to_vec(),
                ..WorldFilter::default()
            },
            proto::world::MAX_WORLD_OBJECTS,
        )?;
        if world.partial {
            continue;
        }
        for g in part {
            found.entry(proto::guid_hex(g)).or_insert(None);
        }
        for o in world.objects {
            found.insert(proto::guid_hex(&o.guid), Some(o));
        }
    }
    let mut bytes: HashMap<String, Vec<u8>> = HashMap::new();
    if client.version() >= 11 {
        for part in guids.chunks(1024) {
            for (g, b) in client.object_bytes(part.to_vec(), FROM, LEN)? {
                bytes.insert(proto::guid_hex(&g), b);
            }
        }
    }
    for a in &mut run.actors {
        let guid = a.guid.to_string();
        match found.get(&guid) {
            Some(Some(o)) => {
                a.position = o.position.or(a.position);
                a.deaf = !o.listening;
            }
            Some(None) => a.here = Here::Removed,
            None => {}
        }
        if let Some(b) = bytes.get(&guid) {
            a.model.read(&a.class, &Bytes(b), now);
        }
    }
    let current = client.mission()?.current;
    run.checkpoint = current.as_ref().map(|c| c.number as i32);
    run.checkpoint_actor = current.and_then(|c| {
        let guid = proto::guid_hex(&c.guid);
        run.actors.iter().position(|a| a.guid.to_string() == guid)
    });
    run.on_screen = Some(goal(client).unwrap_or(0));
    remember(&mut run, client)?;
    // A timer on the screen: from when it was started, when that is known.
    for i in 0..run.actors.len() {
        let Model::MissionTimer {
            start: Some(m),
            duration,
            state: TimerState::Running { due, .. },
            ..
        } = &run.actors[i].model
        else {
            continue;
        };
        let (h, duration, at) = (hex(m.hash), *duration, *due);
        let started = run.journal.iter().rev().find_map(|e| match &e.what {
            What::Send { hash, .. } if *hash == h => Some(e.time),
            _ => None,
        });
        if let Some(t) = started
            && at >= run.time + duration
            && let Model::MissionTimer {
                state: TimerState::Running { due, .. },
                ..
            } = &mut run.actors[i].model
        {
            *due = t + duration;
        }
    }
    Ok(run)
}

fn goal(client: &mut Client) -> Option<u32> {
    let word = |b: Vec<u8>| b.try_into().ok().map(u32::from_le_bytes);
    let at = word(client.peek(CURRENT_GOAL.0, 4).ok()?)?;
    word(client.peek(at.checked_add(CURRENT_GOAL.1)?, 4).ok()?)
}

/// The messages of the scope the module still has in its journal become
/// the history of the run.
fn remember(run: &mut Run, client: &mut Client) -> LinkResult<()> {
    let now = run.time;
    let mut after = 0;
    loop {
        let batch = client.events(after, mask::ALL_V8, 500)?;
        after = batch.next.saturating_sub(1);
        for e in &batch.events {
            let EventBody::Message { hash, .. } = &e.body else {
                continue;
            };
            let Some(name) = run.names.get(hash).cloned() else {
                continue;
            };
            run.time = f64::from(e.sim_time_ms) / 1000.0;
            run.log(What::Send {
                from: Who::engine(),
                message: name,
                hash: hex(*hash),
                to: Vec::new(),
                target: None,
                engine: false,
                depth: 0,
                cause: None,
            });
        }
        if batch.events.len() < 500 {
            break;
        }
    }
    run.time = now;
    Ok(())
}

impl Model {
    /// Takes the state from the memory of the object (offsets:
    /// `data/gf2/class_behavior.toml`; `MissionTimer` — `0x0090EA70`).
    /// `now` — the time of the simulation, ms.
    fn read(&mut self, class: &str, b: &Bytes<'_>, now: u32) {
        let seconds = |ms: u32| f64::from(ms) / 1000.0;
        match self {
            Self::MultiManager {
                remaining, next, ..
            } => {
                if let Some(v) = b.u32(0x60) {
                    *remaining = v as i32;
                }
                if let Some(v) = b.u8(0x5D) {
                    *next = usize::from(v);
                }
            }
            Self::AndGate { got, .. } => {
                if let Some(v) = b.u32(0x74) {
                    *got = v as u8;
                }
            }
            Self::OrGate { locked_until, .. } => {
                if let Some(v) = b.u32(0x90) {
                    *locked_until = seconds(v);
                }
            }
            Self::VariableWatcher {
                activate,
                keep,
                fired,
                active,
                ..
            } => {
                if let Some(v) = b.u32(0x84) {
                    *fired = v as i32;
                }
                // Its variable is looked up on activation; while it watches
                // it does not hear `activate` (unless it keeps on).
                let (Some(index), Some(subscribed)) = (b.u32(0x74), b.u16(0x58)) else {
                    return;
                };
                *active = index != u32::MAX && (*keep || activate.is_none() || subscribed == 0);
            }
            Self::MissionTimer {
                duration, state, ..
            } => {
                let (Some(flags), Some(due)) = (b.u32(0xB0), b.u32(0xB4)) else {
                    return;
                };
                *state = if flags & 8 == 0 {
                    TimerState::Idle
                } else if flags & 1 != 0 {
                    // The one on the screen counts in the interface: only
                    // that it runs is known here.
                    TimerState::Running {
                        due: seconds(now) + *duration,
                        generation: 0,
                    }
                } else if flags & 4 != 0 {
                    TimerState::Paused {
                        left: seconds(due.saturating_sub(now)),
                    }
                } else {
                    TimerState::Running {
                        due: seconds(due),
                        generation: 0,
                    }
                };
            }
            Self::Trigger {
                remaining, switch, ..
            } => {
                let enter_exit = class == "EnterExitTrigger";
                let flags = b.u32(if enter_exit { 0x180 } else { 0x1C4 });
                if let Some(f) = flags {
                    *switch = if f & 1 != 0 { Switch::On } else { Switch::Off };
                }
                if !enter_exit
                    && let Some(left) = remaining
                    && let Some(v) = b.u32(0x1F8)
                {
                    *left = v;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_of_objects_is_their_state() {
        let mut raw = vec![0u8; usize::from(LEN)];
        let mut put = |at: usize, v: u32| {
            let at = at - usize::from(FROM);
            raw[at..at + 4].copy_from_slice(&v.to_le_bytes());
        };
        put(0x74, 0b101);
        put(0x1C4, 0x20);
        put(0x1F8, 2);
        let mut gate = Model::AndGate {
            conditions: Vec::new(),
            send: None,
            reset: None,
            got: 0,
        };
        gate.read("AndEventGate", &Bytes(&raw), 0);
        assert!(matches!(gate, Model::AndGate { got: 5, .. }));
        let mut t = Model::Trigger {
            toggle: None,
            enable: None,
            disable: None,
            on_enter: None,
            on_exit: None,
            on_leave: false,
            remaining: Some(3),
            switch: Switch::Unknown,
        };
        t.read("TriggerBox", &Bytes(&raw), 0);
        assert!(matches!(
            t,
            Model::Trigger {
                switch: Switch::Off,
                remaining: Some(2),
                ..
            }
        ));
        // Too few bytes change nothing.
        gate.read("AndEventGate", &Bytes(&raw[..4]), 0);
        assert!(matches!(gate, Model::AndGate { got: 5, .. }));
    }
}
