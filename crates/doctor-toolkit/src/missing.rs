//! What a resource needs and the stream it went into does not have.
//!
//! A model made after one of the game keeps its materials, collision and
//! effects. In the stream of that model they are there; in another stream
//! the game finds only what the streams loaded with it hold
//! (`docs/analysis/resource-placement.md`), and draws the rest without
//! them. [`Search::collect`] finds copies of what is missing, and of what those
//! need in turn; [`bring`] adds them for edits that were already made, from
//! the findings of the check ([`crate::validate`]).
//!
//! Copies keep their ids: the same resource in several streams is how the
//! game itself shares them.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::container::ustream::{ResourceHeader, StreamLayout};
use crate::create::{
    self, Provided, ReferenceChecker, TYPE_MATERIAL, TYPE_METAMODEL, TYPE_SIMGROUP, Target,
};
use crate::game::{GameInstance, ResourceIndex, StreamFile};
use crate::navigation::placement;
use crate::resource::doc::effect;
use crate::resource::mesh::{TYPE_MESH, TYPE_MESH_VOLATILE};
use crate::resource::texture::{TYPE_TG4D, TYPE_TG4H};
use crate::validate::{Check, Finding};
use crate::workspace::{NewResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result};

/// Order of resources in a stream: what is named comes before what names it.
pub(crate) fn rank(type_id: u32) -> u8 {
    match type_id {
        TYPE_TG4H | TYPE_TG4D => 0,
        TYPE_MATERIAL => 1,
        TYPE_MESH | TYPE_MESH_VOLATILE => 2,
        TYPE_METAMODEL => 4,
        TYPE_SIMGROUP => 5,
        _ => 3,
    }
}

/// What the workspace adds to each stream, for references.
pub(crate) fn added_provided(ws: &Workspace) -> HashMap<String, Provided> {
    let mut out: HashMap<String, Provided> = HashMap::new();
    for c in ws.changes() {
        let Some(added) = &c.added else { continue };
        // GUIDs and texture names are in the headers. Do not fetch every
        // earlier mesh and collision in the project for every new model.
        let data = if c.key.type_id == TYPE_MATERIAL {
            ws.data(&c.key).ok().flatten()
        } else {
            None
        };
        out.entry(c.key.stream.clone())
            .or_default()
            .add(&added.header(&c.key, c.payload.size), data.as_deref());
    }
    out
}

/// The streams of the game and of the workspace that hold `target`.
/// `materials`: [`crate::resource::material::game_copies`], read when a
/// material is asked for.
pub(crate) fn holders(
    game: &GameInstance,
    index: &ResourceIndex,
    added: &HashMap<String, Provided>,
    materials: &mut Option<HashMap<u32, Vec<(usize, usize)>>>,
    target: &Target,
) -> Vec<String> {
    let name = |s: usize| game.streams()[s].stream_name();
    let mut out: Vec<String> = match target {
        Target::Guid(ids) => index
            .entries
            .iter()
            .filter(|e| e.header.ids == *ids && e.header.type_id != TYPE_MESH_VOLATILE)
            .map(|e| name(e.stream as usize))
            .collect(),
        Target::Texture(h) => index
            .entries
            .iter()
            .filter(|e| e.header.type_id == TYPE_TG4H && e.header.ids[3] == *h)
            .map(|e| name(e.stream as usize))
            .collect(),
        Target::Material(h) => materials
            .get_or_insert_with(|| crate::resource::material::game_copies(game))
            .get(h)
            .map(|l| l.iter().map(|&(s, _)| name(s)).collect())
            .unwrap_or_default(),
    };
    let mut own: Vec<String> = added
        .iter()
        .filter(|(_, p)| p.provides(target))
        .map(|(s, _)| s.clone())
        .collect();
    own.sort();
    out.extend(own);
    let mut seen = HashSet::new();
    out.retain(|s| seen.insert(s.clone()));
    out
}

/// Where the data of a resource is.
enum Place {
    Game(usize, usize),
    Added(ResourceKey),
}

/// The resources of one stream by what they are named by.
struct Source {
    items: Vec<(ResourceHeader, Place)>,
    /// `(name, target)` of the textures and effects, read when an effect
    /// asks for one.
    names: Option<Vec<(String, Target)>>,
}

/// Finds what a stream lacks. Made once for several streams: what it reads
/// is kept.
pub(crate) struct Search<'a, 'b> {
    game: &'a GameInstance,
    ws: &'b Workspace,
    checker: &'b mut ReferenceChecker<'a>,
    added: HashMap<String, Provided>,
    sources: HashMap<String, Source>,
}

/// Copies for a stream, and what no stream asked has.
#[derive(Default)]
pub(crate) struct Copies {
    pub edits: Vec<NewResourceEdit>,
    pub left: Vec<Target>,
}

impl<'a, 'b> Search<'a, 'b> {
    /// Stock references only depend on the open game. Always take a fresh
    /// snapshot of the workspace, including additions from earlier imports.
    pub fn new(checker: &'b mut ReferenceChecker<'a>, ws: &'b Workspace) -> Self {
        Self {
            game: checker.game(),
            ws,
            checker,
            added: added_provided(ws),
            sources: HashMap::new(),
        }
    }

    /// `stream` and the streams loaded with it.
    pub fn scope(&mut self, stream: &str) -> Vec<String> {
        let names = self.ws.load_scope(self.checker.parents(), stream);
        let of_game: Vec<usize> = names
            .iter()
            .filter_map(|s| self.game.find_stream(s))
            .collect();
        crate::validate::load_scope(self.game, self.checker, names, &of_game)
    }

    fn provided(&mut self, scope: &[String], target: &Target, local_only: bool) -> bool {
        scope.iter().any(|s| {
            self.added.get(s).is_some_and(|p| p.provides(target))
                || self.game.find_stream(s).is_some_and(|i| {
                    if local_only {
                        self.checker.provides_here(i, target)
                    } else {
                        self.checker.provides(i, target)
                    }
                    .unwrap_or(false)
                })
        })
    }

    fn source(&mut self, stream: &str) -> Result<&mut Source> {
        if !self.sources.contains_key(stream) {
            let mut items = Vec::new();
            let mut there = HashSet::new();
            if let Some(s) = self.game.find_stream(stream) {
                let file = self.game.open_stream(s)?;
                for (i, r) in file.layout().resources.iter().enumerate() {
                    there.insert((r.header.type_id, r.header.ids));
                    items.push((r.header, Place::Game(s, i)));
                }
            }
            for c in self.ws.changes().filter(|c| c.key.stream == stream) {
                if let Some(added) = &c.added
                    && !there.contains(&(c.key.type_id, c.key.ids))
                {
                    items.push((
                        added.header(&c.key, c.payload.size),
                        Place::Added(c.key.clone()),
                    ));
                }
            }
            self.sources
                .insert(stream.to_owned(), Source { items, names: None });
        }
        Ok(self.sources.get_mut(stream).expect("just inserted"))
    }

    fn data(&self, place: &Place) -> Result<Vec<u8>> {
        match place {
            Place::Game(stream, i) => self.ws.current_data(self.game, *stream, *i),
            Place::Added(key) => self
                .ws
                .data(key)?
                .ok_or_else(|| Error::InvalidArgument(format!("{key} has no data"))),
        }
    }

    /// The resources of `stream` that are `target`, with their halves.
    fn find(&mut self, stream: &str, target: &Target) -> Result<Vec<(ResourceHeader, Vec<u8>)>> {
        self.source(stream)?;
        let source = &self.sources[stream];
        let mut found: Vec<usize> = Vec::new();
        for (i, (header, place)) in source.items.iter().enumerate() {
            let is = match target {
                Target::Guid(ids) => header.ids == *ids && header.type_id != TYPE_SIMGROUP,
                Target::Texture(h) => {
                    matches!(header.type_id, TYPE_TG4H | TYPE_TG4D) && header.ids[3] == *h
                }
                Target::Material(h) => {
                    header.type_id == TYPE_MATERIAL
                        && self.data(place)?.get(8..12) == Some(&h.to_le_bytes()[..])
                }
            };
            if is {
                found.push(i);
                // A material or a model once; a texture is of two halves.
                if matches!(target, Target::Material(_)) {
                    break;
                }
            }
        }
        for i in found.clone() {
            let of = &source.items[i].0;
            for (j, (header, _)) in source.items.iter().enumerate() {
                if !found.contains(&j)
                    && create::are_halves((of.type_id, of.ids), (header.type_id, header.ids))
                {
                    found.push(j);
                }
            }
        }
        found
            .into_iter()
            .map(|i| {
                let (header, place) = &source.items[i];
                Ok((*header, self.data(place)?))
            })
            .collect()
    }

    /// What `stream` calls `name`: a texture or an effect.
    fn named(&mut self, stream: &str, texture: bool, name: &str) -> Result<Option<Target>> {
        if self.source(stream)?.names.is_none() {
            let mut names = Vec::new();
            for (header, place) in &self.sources[stream].items {
                let read = match header.type_id {
                    TYPE_TG4H => crate::resource::tg4::Tg4Header::parse(&self.data(place)?)
                        .ok()
                        .map(|h| (h.name, Target::Texture(header.ids[3]))),
                    effect::TYPE_VFX => {
                        effect::name(&self.data(place)?).map(|n| (n, Target::Guid(header.ids)))
                    }
                    _ => None,
                };
                names.extend(read);
            }
            self.source(stream)?.names = Some(names);
        }
        let names = self.sources[stream].names.as_ref().expect("just read");
        Ok(names
            .iter()
            .find(|(n, t)| {
                matches!(t, Target::Texture(_)) == texture && n.eq_ignore_ascii_case(name)
            })
            .map(|(_, t)| *t))
    }

    /// Copies of what `wanted` names and stream `into` does not reach, and
    /// of what the copies need, from the first of `from` that has each.
    /// `given`: what goes into the stream besides. `into` gets them before
    /// its resource `before` (at the end when none).
    pub fn collect(
        &mut self,
        into: &str,
        wanted: Vec<Target>,
        mut given: Provided,
        from: &mut dyn FnMut(&Target) -> Vec<String>,
        before: Option<&ResourceKey>,
    ) -> Result<Copies> {
        let scope = self.scope(into);
        // A zone mesh can enter the render list before optional streams
        // requested by SimGroups. Its materials and textures must be present
        // in the zone or one of its direct TOC prerequisites at that point.
        let resident = self
            .ws
            .new_stream(into)
            .map(|_| self.ws.load_scope(self.checker.parents(), into));
        let mut out = Copies::default();
        // What is not checked elsewhere is not told of when it is nowhere.
        let mut todo: Vec<(Target, bool)> = wanted.into_iter().map(|t| (t, true)).collect();
        let mut seen: HashSet<Target> = HashSet::new();
        while let Some((target, told)) = todo.pop() {
            let strict = resident
                .as_ref()
                .filter(|_| matches!(target, Target::Material(_) | Target::Texture(_)));
            if !seen.insert(target)
                || given.provides(&target)
                || self.provided(strict.unwrap_or(&scope), &target, strict.is_some())
            {
                continue;
            }
            let streams = from(&target);
            let mut found = Vec::new();
            for stream in &streams {
                found = self.find(stream, &target)?;
                if !found.is_empty() {
                    break;
                }
            }
            // Textures of no stream are the engine's own.
            if found.is_empty() && told && !matches!(target, Target::Texture(_)) {
                out.left.push(target);
            }
            for (header, data) in found {
                given.add(&header, Some(&data));
                for t in create::references(header.type_id, &data)? {
                    todo.push((t, true));
                }
                if header.type_id == TYPE_METAMODEL {
                    // Left out by `references`, but a venue's shell names its
                    // collision so and the game needs it (`level::copy_zone`).
                    for r in crate::resource::metamodel::resource_refs(&data)? {
                        todo.push((Target::Guid(r.guid()), false));
                    }
                }
                if header.type_id == effect::TYPE_VFX
                    && let Ok(uses) = effect::uses(&data)
                {
                    let names = (uses.textures.iter().map(|n| (true, n)))
                        .chain(uses.effects.iter().map(|n| (false, n)));
                    for (texture, name) in names {
                        for stream in &streams {
                            if let Some(t) = self.named(stream, texture, name)? {
                                todo.push((t, false));
                                break;
                            }
                        }
                    }
                }
                out.edits.push(NewResourceEdit {
                    stream: into.to_owned(),
                    header,
                    data,
                    storage: StorageChoice::Refpack,
                    before: before.cloned(),
                });
            }
        }
        let mut keys = HashSet::new();
        out.edits
            .retain(|e| keys.insert((e.header.type_id, e.header.ids)));
        // A header before its data, a mesh before its volatile half.
        out.edits.sort_by_key(|e| {
            let half = matches!(e.header.type_id, TYPE_TG4D | TYPE_MESH_VOLATILE);
            let whole = match e.header.type_id {
                TYPE_MESH_VOLATILE => e.header.ids.map(|i| !i),
                TYPE_TG4H | TYPE_TG4D => [0, 0, e.header.ids[2], e.header.ids[3]],
                _ => e.header.ids,
            };
            (rank(e.header.type_id), whole, half)
        });
        Ok(out)
    }
}

/// What [`bring`] added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Brought {
    /// Resources added to the workspace.
    pub resources: usize,
    /// The streams they went into.
    pub streams: Vec<String>,
    /// What is in no stream, in words.
    pub left: Vec<String>,
}

/// Whether [`bring`] can do something about `finding`.
pub fn can_bring(finding: &Finding) -> bool {
    matches!(finding.check, Check::Reference(_)) && !finding.holders.is_empty()
}

/// Adds to the workspace, as one operation, copies of what the resources of
/// `findings` name and their streams do not reach, where the check said a
/// copy is needed.
pub fn bring(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    findings: &[Finding],
) -> Result<Brought> {
    let mut wanted: BTreeMap<String, Vec<Target>> = BTreeMap::new();
    // How much of what is wanted a stream has: copies from one stream fit
    // each other best (streams differ in their versions of a material).
    let mut score: HashMap<String, usize> = HashMap::new();
    for finding in findings.iter().filter(|f| can_bring(f)) {
        let Check::Reference(target) = finding.check else {
            continue;
        };
        for stream in &finding.copies {
            let list = wanted.entry(stream.clone()).or_default();
            if !list.contains(&target) {
                list.push(target);
            }
        }
        for holder in &finding.holders {
            *score.entry(holder.clone()).or_default() += 1;
        }
    }
    let added = added_provided(ws);
    let mut materials = None;
    let mut edits = Vec::new();
    let mut out = Brought::default();
    {
        let mut checker = ReferenceChecker::new(game)?;
        let mut search = Search::new(&mut checker, ws);
        for (into, targets) in wanted {
            let before = first_model(game, ws, &into)?;
            let copies = search.collect(
                &into,
                targets,
                Provided::default(),
                &mut |t| {
                    let mut list = holders(game, index, &added, &mut materials, t);
                    list.sort_by_key(|s| {
                        std::cmp::Reverse(score.get(s).copied().unwrap_or_default())
                    });
                    list
                },
                before.as_ref(),
            )?;
            for t in copies.left {
                let text = t.text();
                if !out.left.contains(&text) {
                    out.left.push(text);
                }
            }
            if !copies.edits.is_empty() {
                out.streams.push(into);
                edits.extend(copies.edits);
            }
        }
    }
    out.resources = edits.len();
    if !edits.is_empty() {
        let label = format!("Copy what is missing into {}", out.streams.join(", "));
        ws.add_resources(game, &label, &edits)?;
    }
    Ok(out)
}

/// The first resource of the original stream `into` that names others:
/// copies go before it, so that they load before every model of the stream,
/// the added ones included. None for a stream the workspace creates.
fn first_model(game: &GameInstance, ws: &Workspace, into: &str) -> Result<Option<ResourceKey>> {
    if ws.new_stream(into).is_some() {
        return Ok(None);
    }
    let Some(stream) = game.find_stream(into) else {
        return Ok(None);
    };
    let original = StreamFile::open(game.original_path(&game.streams()[stream]))?;
    let layout: &StreamLayout = original.layout();
    Ok(layout
        .resources
        .iter()
        .find(|r| matches!(r.header.type_id, TYPE_MESH | TYPE_METAMODEL | TYPE_SIMGROUP))
        .map(|r| ResourceKey::new(into, &r.header)))
}

/// The streams `list` of users of a target that need a copy of it: the rule
/// of [`placement::place`].
pub(crate) fn copy_streams(
    list: &[String],
    ancestors: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    placement::place_by(list, |u| ancestors[u].as_slice())
}
