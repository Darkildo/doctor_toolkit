//! Content groups and edits across streams. The logical location of an asset
//! remains a ResourceKey, even when several locations have the same bytes.
//! Paired resources are hashed and replaced together.

mod cache;
mod replace;
pub use replace::Replacement;

use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use crate::game::{GameInstance, StreamFile, cache::Cache};
use crate::navigation::GameIndex;
use crate::resource::mesh::{TYPE_MESH, TYPE_MESH_VOLATILE};
use crate::resource::texture::{TYPE_TG4D, TYPE_TG4H};
use crate::workspace::{Change, ResourceKey, Workspace};
use crate::{Error, Result, work};

/// An asset in one stream. For workspace-only additions that have no file
/// position yet, stream and/or resource can be usize::MAX. Edit by key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub key: ResourceKey,
    pub stream: usize,
    pub resource: usize,
    pub companions: Vec<ResourceKey>,
    pub added: bool,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub digest: String,
    /// Decompressed size of one complete asset including its companions.
    pub bytes: u64,
    pub placements: Vec<Placement>,
}

/// Resolved references in the supplied navigation index.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Links {
    pub uses: Vec<ResourceKey>,
    pub used_by: Vec<ResourceKey>,
}

#[derive(Debug)]
pub struct Catalog {
    pub groups: Vec<Group>,
    by_key: HashMap<ResourceKey, usize>,
    by_id: HashMap<(u32, [u32; 4]), Vec<usize>>,
    root: PathBuf,
    snapshot: Option<String>,
}

type Row = (Placement, [u8; 32], u64);

impl Catalog {
    /// Visits streams once in parallel. Groups and placements follow file
    /// order, independent of the order in which the workers finish.
    pub fn build(game: &GameInstance, workspace: Option<&Workspace>) -> Result<Self> {
        if let Some(ws) = workspace {
            ws.check_snapshot(game)?;
        }
        let mut added = BTreeMap::<&str, Vec<&Change>>::new();
        let mut changed = HashSet::new();
        if let Some(ws) = workspace {
            for c in ws.changes() {
                changed.insert(c.key.stream.as_str());
                if c.is_added() && !c.removed {
                    added.entry(&c.key.stream).or_default().push(c);
                }
            }
        }
        work::check()?;
        let cache = Cache::for_game(game, cache::TAG);
        let mut cached = cache
            .as_ref()
            .and_then(Cache::read)
            .and_then(|bytes| cache::decode(game, &bytes));
        let refresh = cached.as_ref().is_none_or(|rows| {
            changed.is_empty() && !game.has_staged() && rows.iter().any(Option::is_none)
        });
        let mut inputs = Vec::new();
        let mut dirty = Vec::new();
        let base_len = game.disk_stream_count();
        for (i, file) in game.streams().iter().enumerate() {
            let name = file.stream_name();
            let extra = added.remove(name.as_str()).unwrap_or_default();
            let overlay = changed.contains(name.as_str()) || game.is_staged(i);
            if i < base_len {
                dirty.push(overlay);
            }
            let rows = if overlay {
                None
            } else {
                cached.as_mut().and_then(|c| c.get_mut(i)?.take())
            };
            inputs.push((i, extra, rows));
        }
        inputs.extend(added.into_values().map(|extra| (usize::MAX, extra, None)));
        work::stage(work::Stage::Reading, inputs.len());
        let task = work::current();
        let streams = inputs
            .into_par_iter()
            .map(|(i, added, rows)| {
                let scan = || {
                    work::check()?;
                    if let Some(found) = rows {
                        work::advance();
                        return Ok(found);
                    }
                    let view = View::open(game, workspace, i, added)?;
                    let mut found = Vec::new();
                    for (j, key) in view.keys.iter().enumerate() {
                        work::check()?;
                        if view.hidden.contains(&j) || view.paired.contains(&j) {
                            continue;
                        }
                        let (p, bytes) = view.asset(j)?;
                        found.push((p, digest_bytes(key.type_id, &bytes), total(&bytes)));
                    }
                    work::advance();
                    Ok(found)
                };
                match &task {
                    Some(t) => t.run(scan),
                    None => scan(),
                }
            })
            .collect::<Result<Vec<_>>>()?;
        work::check()?;
        if refresh && let Some(cache) = cache {
            cache::save(&cache, &streams, &dirty);
        }
        let count = streams.iter().map(Vec::len).sum::<usize>();
        let mut out = Self {
            root: game.root().to_owned(),
            snapshot: game.database().map(|d| d.snapshot_sha256().into()),
            groups: Vec::with_capacity(count / 2),
            by_key: HashMap::with_capacity(count),
            by_id: HashMap::with_capacity(count / 2),
        };
        let mut hashes = HashMap::with_capacity(count / 2);
        for (p, hash, bytes) in streams.into_iter().flatten() {
            let group = *hashes.entry(hash).or_insert_with(|| {
                out.groups.push(Group {
                    digest: hex(&hash),
                    bytes,
                    placements: Vec::new(),
                });
                out.groups.len() - 1
            });
            for key in std::iter::once(&p.key).chain(&p.companions) {
                if out.by_key.insert(key.clone(), group).is_some() {
                    return Err(Error::InvalidArgument(format!("ambiguous resource {key}")));
                }
                let groups = out.by_id.entry((key.type_id, key.ids)).or_default();
                if !groups.contains(&group) {
                    groups.push(group);
                }
            }
            out.groups[group].placements.push(p);
        }
        work::check()?;
        Ok(out)
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn group_for(&self, key: &ResourceKey) -> Option<usize> {
        self.by_key.get(key).copied()
    }

    /// All versions of these identifiers, including the current group.
    pub fn variants(&self, key: &ResourceKey) -> Vec<usize> {
        self.by_id
            .get(&(key.type_id, key.ids))
            .cloned()
            .unwrap_or_default()
    }

    /// The graph contains only references the supplied GameIndex can read
    /// and resolve. Hide internal references from a header to its own data.
    pub fn links(&self, group: usize, index: &GameIndex) -> Links {
        let Some(g) = self.groups.get(group) else {
            return Links::default();
        };
        let mut uses = BTreeSet::new();
        let mut used_by = BTreeSet::new();
        for p in &g.placements {
            for key in std::iter::once(&p.key).chain(&p.companions) {
                let Some(id) = index.find_key(key) else {
                    continue;
                };
                for (_, targets) in index.uses(id) {
                    uses.extend(targets.iter().copied());
                }
                used_by.extend(index.used_by(id).iter().map(|&(from, _)| from));
            }
        }
        let keys = |ids: BTreeSet<_>| {
            ids.into_iter()
                .map(|id| index.key(id))
                .filter(|key| self.group_for(key) != Some(group))
                .collect()
        };
        Links {
            uses: keys(uses),
            used_by: keys(used_by),
        }
    }
}

fn total(parts: &[Vec<u8>]) -> u64 {
    parts.iter().map(|p| p.len() as u64).sum()
}

fn digest(kind: u32, parts: &[Vec<u8>]) -> String {
    hex(&digest_bytes(kind, parts))
}

fn hex(hash: &[u8; 32]) -> String {
    let digits = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in hash {
        out.push(digits[usize::from(byte >> 4)] as char);
        out.push(digits[usize::from(byte & 15)] as char);
    }
    out
}

fn digest_bytes(kind: u32, parts: &[Vec<u8>]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(kind.to_le_bytes());
    for bytes in parts {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hash.finalize().into()
}

fn is_half(kind: u32) -> bool {
    matches!(kind, TYPE_TG4D | TYPE_MESH_VOLATILE)
}

/// One stream with its workspace overlay. Look up both components by their
/// identifiers even if added later or stored in non-adjacent blocks.
struct View<'a> {
    stream: usize,
    file: Option<StreamFile>,
    original: Option<StreamFile>,
    ws: Option<&'a Workspace>,
    keys: Vec<ResourceKey>,
    hidden: HashSet<usize>,
    companions: HashMap<usize, usize>,
    paired: HashSet<usize>,
}

impl<'a> View<'a> {
    fn open(
        game: &GameInstance,
        ws: Option<&'a Workspace>,
        stream: usize,
        added: Vec<&Change>,
    ) -> Result<Self> {
        let mut file = None;
        let mut original = None;
        let mut keys = Vec::new();
        if let Some(info) = game.streams().get(stream) {
            let name = info.stream_name();
            let open = game.open_stream(stream)?;
            if ws.is_some_and(|w| w.wrote_stream(&name)) && game.has_backup(info) {
                original = Some(StreamFile::open(game.original_path(info))?);
            }
            keys.extend(
                open.layout()
                    .resources
                    .iter()
                    .map(|r| ResourceKey::new(&name, &r.header)),
            );
            file = Some(open);
        }
        if !added.is_empty() {
            let existing: HashSet<_> = keys.iter().collect();
            let extra: Vec<_> = added
                .iter()
                .filter(|c| !existing.contains(&c.key))
                .map(|c| c.key.clone())
                .collect();
            keys.extend(extra);
        }
        let mut hidden = HashSet::new();
        let mut halves = HashMap::<(u32, u32), Vec<usize>>::new();
        for (j, key) in keys.iter().enumerate() {
            if ws.and_then(|w| w.change(key)).is_some_and(|c| c.removed) {
                hidden.insert(j);
            }
            if is_half(key.type_id) {
                halves
                    .entry((key.type_id, key.name_id()))
                    .or_default()
                    .push(j);
            }
        }
        let mut companions = HashMap::new();
        let mut paired = HashSet::new();
        for (j, key) in keys.iter().enumerate() {
            let tag = match key.type_id {
                TYPE_MESH => (TYPE_MESH_VOLATILE, !key.name_id()),
                TYPE_TG4H => (TYPE_TG4D, key.name_id()),
                _ => continue,
            };
            for &i in halves.get(&tag).into_iter().flatten() {
                let half = &keys[i];
                if !crate::create::are_halves((key.type_id, key.ids), (half.type_id, half.ids)) {
                    continue;
                }
                if hidden.contains(&j) || hidden.contains(&i) {
                    hidden.extend([j, i]);
                    continue;
                }
                if companions.insert(j, i).is_some() || !paired.insert(i) {
                    return Err(Error::InvalidArgument(format!("ambiguous companion {key}")));
                }
            }
        }
        Ok(Self {
            stream,
            file,
            original,
            ws,
            keys,
            hidden,
            companions,
            paired,
        })
    }

    fn data(&self, j: usize) -> Result<Vec<u8>> {
        let key = &self.keys[j];
        if let Some(ws) = self.ws
            && let Some(data) = ws.data(key)?
        {
            return Ok(data);
        }
        if let Some(file) = &self.original
            && let Some(i) = key.find_in(file.layout())
        {
            return file.resource_data(i);
        }
        self.file
            .as_ref()
            .ok_or_else(|| Error::InvalidArgument(format!("no data for {key}")))?
            .resource_data(j)
    }

    fn asset(&self, j: usize) -> Result<(Placement, Vec<Vec<u8>>)> {
        let key = &self.keys[j];
        let half = self.companions.get(&j);
        let mut parts = vec![self.data(j)?];
        let mut companions = Vec::new();
        if let Some(&i) = half {
            parts.push(self.data(i)?);
            companions.push(self.keys[i].clone());
        }
        let resource = if self
            .file
            .as_ref()
            .is_some_and(|f| j < f.layout().resources.len())
        {
            j
        } else {
            usize::MAX
        };
        let added = self
            .ws
            .and_then(|w| w.change(key))
            .is_some_and(Change::is_added);
        let placement = Placement {
            key: key.clone(),
            stream: self.stream,
            resource,
            companions,
            added,
        };
        Ok((placement, parts))
    }
}

#[cfg(test)]
mod tests;
