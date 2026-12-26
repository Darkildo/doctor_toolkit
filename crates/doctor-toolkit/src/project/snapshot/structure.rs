//! Structural edits form one group. In particular a TOC entry cannot be
//! selected separately from its stream, or a texture from one of its halves.
//! Reuse the workspace validators in disposable storage during preview.
use super::*;
use crate::navigation::{
    GameIndex,
    index::{Coverage, default_cache_file},
};
use crate::workspace::{AddedResourceEdit, NewResourceEdit, NewStream};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub source: ResourceKey,
    pub field: String,
    pub target: Option<ResourceKey>,
    pub unresolved: Option<String>,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Structure {
    pub added: Vec<Change>,
    pub removed: Vec<Change>,
    pub streams: Vec<NewStream>,
    /// Includes mesh data that the writer removes implicitly.
    pub affected: Vec<ResourceKey>,
    pub dependencies: Vec<Link>,
    pub coverage: Coverage,
    pub conflict: Option<String>,
}

impl Structure {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.streams.is_empty()
    }

    pub(super) fn preview(
        ws: &Workspace,
        source: &GameInstance,
        target: &GameInstance,
    ) -> Result<Self> {
        let mut plan = Self {
            added: ws.changes().filter(|c| c.is_added()).cloned().collect(),
            removed: ws.changes().filter(|c| c.removed).cloned().collect(),
            streams: ws.new_streams().cloned().collect(),
            ..Default::default()
        };
        if !plan.is_empty() {
            let result = work::on_copy(|| plan.check(ws, source, target));
            match result {
                Err(Error::InvalidArgument(why)) => plan.conflict = Some(why),
                other => other?,
            }
        }
        Ok(plan)
    }

    fn check(
        &mut self,
        ws: &Workspace,
        source: &GameInstance,
        target: &GameInstance,
    ) -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| Error::io(std::env::temp_dir(), e))?;
        let mut draft = Workspace::for_project(target, &dir.path().join("preview"))?;
        self.add(ws, target, &mut draft)?;
        for change in &self.added {
            let key = &change.key;
            if pairs::paired(key)
                && self
                    .added
                    .iter()
                    .filter(|c| {
                        c.key.stream == key.stream
                            && crate::create::are_halves(
                                (key.type_id, key.ids),
                                (c.key.type_id, c.key.ids),
                            )
                    })
                    .count()
                    != 1
            {
                return Err(invalid(format!(
                    "incomplete or ambiguous added pair: {key}"
                )));
            }
        }
        let task = work::current().unwrap_or_default();
        task.stage(work::Stage::Checking, target.streams().len());
        let cache = default_cache_file(target.root()).filter(|p| {
            target
                .database()
                .is_some_and(|db| db.check_output(p).is_ok())
        });
        let (index, _) = GameIndex::open(target, cache.as_deref(), &|n, total| task.set(n, total));
        task.check()?;
        let keys: Vec<_> = self.removed.iter().map(|c| c.key.clone()).collect();
        let impact = draft.removal_impact(target, &index, &keys)?;
        if let Some(key) = impact.missing.first() {
            return Err(invalid(format!("missing removal target: {key}")));
        }
        for key in &impact.removed {
            work::check()?;
            let from = original(source, key)?;
            let to = original(target, key)?;
            if from != to
                || ws
                    .change(key)
                    .is_some_and(|c| !c.removed || c.made_on() != &from)
            {
                return Err(invalid(format!("removal base changed: {key}")));
            }
        }
        for c in &self.added {
            if let Some(before) = c.added.as_ref().and_then(|a| a.before.as_ref())
                && impact.removed.binary_search(before).is_ok()
            {
                return Err(invalid(format!("removed insertion anchor: {before}")));
            }
        }
        self.affected = impact.removed;
        self.coverage = impact.coverage;
        self.dependencies = impact
            .references
            .into_iter()
            .map(|edge| Link {
                source: edge.source,
                field: edge.field,
                target: Some(edge.target),
                unresolved: None,
            })
            .collect();
        let view = index.with_workspace(target, &draft)?;
        for edge in view.dependencies(self.added.iter().map(|a| &a.key)).links {
            if !edge.incoming {
                self.dependencies.push(Link {
                    source: view.key(edge.placement),
                    field: edge.reference.label.clone(),
                    target: edge.other.map(|id| view.key(id)),
                    unresolved: edge
                        .other
                        .is_none()
                        .then(|| edge.reference.target.describe()),
                });
            }
        }
        self.dependencies.sort();
        self.dependencies.dedup();
        self.remove(target, &mut draft)?;
        Ok(())
    }

    fn add(&self, ws: &Workspace, game: &GameInstance, copy: &mut Workspace) -> Result<()> {
        let mut hashes = HashSet::new();
        for stream in &self.streams {
            work::check()?;
            if !hashes.insert(stream.hash) {
                return Err(invalid(format!("duplicate stream hash: {}", stream.name)));
            }
            copy.add_stream(game, stream.clone())?;
        }
        let mut changes = SourcedChange::default();
        for c in &self.added {
            work::check()?;
            let added = c.added.as_ref().unwrap();
            let data = ws
                .data(&c.key)?
                .ok_or_else(|| invalid(format!("missing addition: {}", c.key)))?;
            if Blob::of(&data) != c.payload {
                return Err(invalid(format!("addition changed: {}", c.key)));
            }
            if let Source::Of(text) = ws.source_for(&c.key, &data)? {
                changes
                    .sources
                    .push(NewSource::new(c.key.clone(), text.as_bytes(), &data));
            }
            changes.put.push(AddedResourceEdit {
                order: added.order,
                resource: NewResourceEdit {
                    stream: c.key.stream.clone(),
                    header: added.header(&c.key, c.payload.size),
                    data,
                    storage: c.storage,
                    before: added.before.clone(),
                },
            });
        }
        copy.change_with_sources(game, "Transfer additions", &changes)?;
        Ok(())
    }

    fn remove(&self, game: &GameInstance, copy: &mut Workspace) -> Result<()> {
        let keys: Vec<_> = self.removed.iter().map(|c| c.key.clone()).collect();
        copy.remove_resources(game, "Transfer removals", &keys)?;
        Ok(())
    }

    pub(super) fn write(
        &self,
        ws: &Workspace,
        game: &GameInstance,
        copy: &mut Workspace,
    ) -> Result<()> {
        if !self.is_empty() {
            self.add(ws, game, copy)?;
            self.remove(game, copy)?;
            copy.squash(0, "Transfer to snapshot")?;
        }
        Ok(())
    }
}

fn original(game: &GameInstance, key: &ResourceKey) -> Result<Blob> {
    let bad = || invalid(format!("missing or ambiguous removal target: {key}"));
    let s = game.find_stream(&key.stream).ok_or_else(bad)?;
    let file = game.open_stream(s)?;
    let mut keys = file
        .layout()
        .resources
        .iter()
        .enumerate()
        .filter(|(_, r)| key.matches(&r.header));
    let (i, _) = keys.next().ok_or_else(bad)?;
    if keys.next().is_some()
        || (pairs::paired(key) && pairs::other(file.layout(), key, i).is_none())
    {
        return Err(bad());
    }
    Ok(Blob::of(&file.resource_data(i)?))
}
