//! Reconstruct the job log from the installed graph, including remapped
//! venue IDs, rotated starts and any dictionary hash collisions.
use super::bad;
use crate::{
    Result,
    game::{GameInstance, ResourceIndex},
    hash::string_id,
    level::TYPE_SIMGROUP,
    npc::families::{Snapshot, influence::Owners},
    resource::{
        logic::TYPE_VARIABLE_DICTIONARY,
        simgroup::{Hash32, SimGroup, Value},
        variabledictionary::VariableDictionary,
    },
    save::{CORLEONE, SavedVariable},
    workspace::Workspace,
};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};

const JOBS: [&str; 6] = [
    "bkmarket", "bkvault", "bkyard", "bksquare", "bkport", "bkestate",
];

#[derive(Debug)]
struct Job {
    id: &'static str,
    key: Hash32,
    start: [f32; 3],
    sites: Vec<i32>,
}

#[derive(Debug)]
pub struct Journal(Vec<Job>);

#[derive(Debug, Serialize)]
pub struct Entry {
    pub id: &'static str,
    pub variable: Hash32,
    pub done: Option<bool>,
    pub start: [f32; 3],
    pub sites: Vec<i32>,
}

#[derive(Debug, Serialize)]
pub struct Progress {
    pub jobs: Vec<Entry>,
    /// Present only for a complete and consistent sequence of saved flags.
    pub next: Option<&'static str>,
    pub complete: bool,
    pub owners: BTreeMap<i32, Option<Hash32>>,
    pub controlled: usize,
}

impl Journal {
    /// Returns None on an ordinary city. The Queens root contains both
    /// the saved variable dictionary and the actual mission trigger boxes.
    pub fn read(
        game: &GameInstance,
        index: &ResourceIndex,
        ws: &Workspace,
    ) -> Result<Option<Self>> {
        let Some(stream) = game.find_stream("gf2/queens") else {
            return Ok(None);
        };
        let entries = index.entries.iter().filter(|e| e.stream as usize == stream);
        let mut keys = BTreeMap::new();
        for e in entries
            .clone()
            .filter(|e| e.header.type_id == TYPE_VARIABLE_DICTIONARY)
        {
            let data = ws.current_data(game, stream, e.resource as usize)?;
            for v in VariableDictionary::parse(&data)?.variables {
                if let Some(id) = v.name.strip_suffix("_done")
                    && JOBS.contains(&id)
                    && (v.kind & 1 == 0 || keys.insert(id.to_owned(), v.hash).is_some())
                {
                    return Err(bad(format!("invalid Brooklyn variable {}", v.name)));
                }
            }
        }
        if keys.is_empty() {
            return Ok(None);
        }
        let mut groups = Vec::new();
        for e in entries.filter(|e| e.header.type_id == TYPE_SIMGROUP) {
            groups.push(SimGroup::parse(&ws.current_data(
                game,
                stream,
                e.resource as usize,
            )?)?);
        }
        let mut jobs = Vec::new();
        let mut ids = HashSet::new();
        let mut seen = HashSet::new();
        for id in JOBS {
            let key = keys
                .remove(id)
                .ok_or_else(|| bad(format!("missing {id}_done in the Queens dictionary")))?;
            if !seen.insert(key.0) {
                return Err(bad("ambiguous Brooklyn variable keys"));
            }
            let mut start = None;
            let mut sites = BTreeMap::new();
            let trigger = format!("{id}_start");
            // The message its goal checks the owner on; missions made before
            // 2.0 did it on the one that shows the goal.
            let first = [format!("{id}_check1"), format!("{id}_ready")];
            let second = [format!("{id}_check2"), format!("{id}_goal2")];
            for g in &groups {
                for o in &g.objects {
                    if o.class == string_id("TriggerBox")
                        && matches!(g.attr(o,string_id("TriggerBase"),4),Some(Value::String(event)) if event == &trigger)
                        && let Some(m) = g.transform(o)
                    {
                        let [x, y, z, _] = m[3];
                        if ![x, y, z].iter().all(|v| v.is_finite())
                            || start.replace([x, y, z]).is_some()
                        {
                            return Err(bad(format!("ambiguous start for {id}")));
                        }
                    }
                    if o.class == string_id("TestBuildingOwnership")
                        && let Some(Value::String(event)) = g.attr(o, o.class, 2)
                        && (first.contains(event) || second.contains(event))
                        && let Some(Value::Int(n)) = g.attr(o, o.class, 0)
                        && (!ids.insert(*n) || sites.insert(second.contains(event), *n).is_some())
                    {
                        return Err(bad(format!("ambiguous business for {id}")));
                    }
                }
            }
            if sites.len() != if id == "bkvault" { 0 } else { 2 } {
                return Err(bad(format!("incomplete business list for {id}")));
            }
            let start = start.ok_or_else(|| bad(format!("missing start for {id}")))?;
            jobs.push(Job {
                id,
                key,
                start,
                sites: sites.into_values().collect(),
            });
        }
        Ok(Some(Self(jobs)))
    }

    pub fn progress(&self, snapshot: &Snapshot) -> Result<Progress> {
        self.lookup(
            snapshot
                .variables
                .as_deref()
                .map_err(|e| bad(e.to_string()))?,
            snapshot.owners.as_ref().map_err(|e| bad(e.to_string()))?,
        )
    }

    pub fn lookup(&self, flags: &[SavedVariable], owned: &Owners) -> Result<Progress> {
        let mut jobs = Vec::new();
        let mut owners = BTreeMap::new();
        let mut next = None;
        let mut consistent = true;
        for job in &self.0 {
            let mut keys = flags.iter().filter(|v| v.hash == job.key);
            let done = match keys.next().map(|v| v.value) {
                Some(1) => Some(true),
                Some(0) => Some(false),
                Some(_) => return Err(bad(format!("invalid completion value for {}", job.id))),
                None => None,
            };
            if keys.next().is_some() {
                return Err(bad(format!("duplicate completion value for {}", job.id)));
            }
            match done {
                Some(false) if next.is_none() => next = Some(job.id),
                Some(true) if next.is_some() => consistent = false,
                None => consistent = false,
                _ => {}
            }
            for id in &job.sites {
                owners.insert(*id, owned.get(id).map(|owner| Hash32(owner.current)));
            }
            jobs.push(Entry {
                id: job.id,
                variable: job.key,
                start: job.start,
                sites: job.sites.clone(),
                done,
            });
        }
        let controlled = owners
            .values()
            .filter(|v| **v == Some(Hash32(CORLEONE)))
            .count();
        Ok(Progress {
            complete: consistent && next.is_none(),
            next: next.filter(|_| consistent),
            jobs,
            owners,
            controlled,
        })
    }
}

#[test]
fn old_saves_do_not_grow_an_unsaved_objective() {
    let journal = Journal(
        JOBS.iter()
            .enumerate()
            .map(|(i, id)| Job {
                id,
                key: Hash32(i as u32),
                start: [0.; 3],
                sites: vec![],
            })
            .collect(),
    );
    let owners = Owners::new();
    let mut flags: Vec<_> = journal
        .0
        .iter()
        .map(|j| SavedVariable {
            hash: j.key,
            value: 0,
        })
        .collect();
    assert!(journal.lookup(&[], &owners).unwrap().next.is_none());
    assert_eq!(
        journal.lookup(&flags, &owners).unwrap().next,
        Some("bkmarket")
    );
    flags[0].value = 1;
    assert_eq!(
        journal.lookup(&flags, &owners).unwrap().next,
        Some("bkvault")
    );
    flags[2].value = 1;
    assert!(journal.lookup(&flags, &owners).unwrap().next.is_none());
    for v in &mut flags {
        v.value = 1;
    }
    assert!(journal.lookup(&flags, &owners).unwrap().complete);
    flags.push(flags[0]);
    assert!(journal.lookup(&flags, &owners).is_err());
}
