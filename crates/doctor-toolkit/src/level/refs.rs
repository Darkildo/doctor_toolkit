//! Which objects name an object by its GUID, in every SimGroup of the game.
//!
//! Objects of one stream name objects of others (a `SpawnPoint` its
//! `SpecificNpcRequester`, a zone's logic the people of another zone): tens
//! of thousands of attributes of the game do. Removing an object of a
//! SimGroup leaves such attributes pointing at nothing, and only a look at
//! the whole game finds them.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use serde::Serialize;

use crate::Result;
use crate::game::GameInstance;
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::workspace::{ResourceKey, Workspace};

use super::TYPE_SIMGROUP;

/// An attribute (or link) that names an object.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Reference {
    /// The object named.
    pub guid: String,
    /// The SimGroup of the attribute.
    pub key: ResourceKey,
    pub object: usize,
    pub class: String,
    /// `SpawnPoint.0`, or `link 2`.
    pub attribute: String,
}

impl std::fmt::Display for Reference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} object {} ({}): {}",
            self.key, self.object, self.class, self.attribute
        )
    }
}

/// Whether the bytes of a SimGroup hold one of `guids`; GUIDs are aligned to
/// four bytes there. Far cheaper than reading the group.
fn holds(data: &[u8], guids: &HashSet<Guid>, first: &HashSet<[u8; 4]>) -> bool {
    data.windows(16).step_by(4).any(|w| {
        first.contains(&w[..4])
            && guids.contains(&Guid(w.try_into().expect("a window of 16 bytes")))
    })
}

fn collect(key: &ResourceKey, group: &SimGroup, guids: &HashSet<Guid>, out: &mut Vec<Reference>) {
    for (o, object) in group.objects.iter().enumerate() {
        let mut found = |guid: &Guid, attribute: String| {
            out.push(Reference {
                guid: guid.to_string(),
                key: key.clone(),
                object: o,
                class: object
                    .class_name()
                    .map_or_else(|| format!("{:08x}", object.class), str::to_owned),
                attribute,
            });
        };
        for packet in group.object_packets(object) {
            for a in &packet.attrs {
                if let Value::Guid(g) = &a.value
                    && guids.contains(g)
                {
                    let class = packet
                        .class_name
                        .map_or_else(|| packet.class.to_string(), str::to_owned);
                    found(g, format!("{class}.{}", a.index));
                }
            }
        }
        for (i, link) in object.links.iter().enumerate() {
            if guids.contains(link) {
                found(link, format!("link {i}"));
            }
        }
    }
}

/// Every attribute and link of the SimGroups of the game and of the
/// workspace, edits included, that names one of `guids`.
pub fn references_to(
    game: &GameInstance,
    ws: &Workspace,
    guids: &HashSet<Guid>,
) -> Result<Vec<Reference>> {
    if guids.is_empty() {
        return Ok(Vec::new());
    }
    let first: HashSet<[u8; 4]> = guids
        .iter()
        .map(|g| g.0[..4].try_into().expect("4 bytes"))
        .collect();
    let look = |key: &ResourceKey, data: &[u8], out: &mut Vec<Reference>| {
        if holds(data, guids, &first)
            && let Ok(group) = SimGroup::parse(data)
        {
            collect(key, &group, guids, out);
        }
    };
    let edited: HashMap<&ResourceKey, &crate::workspace::Change> = ws
        .changes()
        .filter(|c| c.key.type_id == TYPE_SIMGROUP)
        .map(|c| (&c.key, c))
        .collect();
    let work = crate::work::current();
    let of_game: Vec<Vec<Reference>> = game
        .streams()
        .par_iter()
        .enumerate()
        .map(|(stream, info)| {
            if let Some(task) = &work {
                task.check()?;
            }
            let mut out = Vec::new();
            let name = info.stream_name();
            let file = game.open_stream(stream)?;
            for (r, entry) in file.layout().resources.iter().enumerate() {
                if entry.header.type_id != TYPE_SIMGROUP {
                    continue;
                }
                let key = ResourceKey::new(&name, &entry.header);
                if !edited.contains_key(&key) {
                    look(&key, &file.resource_data(r)?, &mut out);
                }
            }
            Ok(out)
        })
        .collect::<Result<_>>()?;
    let mut out: Vec<Reference> = of_game.into_iter().flatten().collect();
    for (key, change) in edited {
        // A tombstone shadows its source but has no new payload.
        if change.removed {
            continue;
        }
        crate::work::check()?;
        look(key, &ws.store().get(&change.payload)?, &mut out);
    }
    out.sort_by(|a, b| (&a.key, a.object, &a.attribute).cmp(&(&b.key, b.object, &b.attribute)));
    Ok(out)
}

/// The objects the edits of the workspace removed from SimGroups of the
/// game (and did not put into another one).
pub fn removed_objects(ws: &Workspace) -> HashSet<Guid> {
    let mut removed = HashSet::new();
    let mut present = HashSet::new();
    for change in ws.changes().filter(|c| c.key.type_id == TYPE_SIMGROUP) {
        let guids = |data: Option<Vec<u8>>| -> HashSet<Guid> {
            data.and_then(|d| SimGroup::parse(&d).ok())
                .map(|g| g.objects.iter().map(|o| o.guid).collect())
                .unwrap_or_default()
        };
        if !change.is_added() {
            removed.extend(guids(ws.original_data(&change.key).ok().flatten()));
        }
        present.extend(guids(ws.data(&change.key).ok().flatten()));
    }
    removed.retain(|g| !present.contains(g));
    removed
}

/// Replace all incoming GUID attributes and links in one SimGroup. The
/// caller must validate the replacement class and load scope. Compare the
/// total with the reviewed list before writing any workspace data.
pub fn retarget(group: &mut SimGroup, from: Guid, to: Guid, expected: usize) -> Result<Vec<u8>> {
    if from == to
        || [from, to]
            .iter()
            .any(|id| id.is_nil() || id.resource_id().is_some())
    {
        return Err(crate::Error::InvalidArgument(
            "expected two distinct object GUIDs".into(),
        ));
    }
    let indices: Vec<_> = (0..group.objects.len()).collect();
    if let Some(target) = group.objects.iter().find(|obj| obj.guid == to)
        && (target.links.contains(&from)
            || group
                .object_packets(target)
                .flat_map(|p| &p.attrs)
                .any(|a| a.value == Value::Guid(from)))
    {
        return Err(crate::Error::InvalidArgument(
            "retargeting would create a self-reference".into(),
        ));
    }
    let count = super::edit::rewire(group, &indices, &HashMap::from([(from, to)]))?;
    if count != expected || count == 0 {
        return Err(crate::Error::InvalidArgument(format!(
            "expected {expected} references, found {count}"
        )));
    }
    let data = group.encode();
    let result = SimGroup::parse(&data)?;
    if !result.references_to(&from).is_empty()
        || result.objects.iter().any(|o| o.links.contains(&from))
    {
        return Err(crate::Error::InvalidArgument(
            "a reference to the original target remains".into(),
        ));
    }
    Ok(data)
}
