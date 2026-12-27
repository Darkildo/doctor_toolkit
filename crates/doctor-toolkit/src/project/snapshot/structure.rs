//! Structural edits form one group. In particular a TOC entry cannot be
//! selected separately from its stream, or a texture from one of its halves.
//! Reuse the workspace validators in disposable storage during preview.
use super::*;
use crate::game::StreamFile;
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
        let (mut source, mut target_now) = (Originals::of(source), Originals::of(target));
        for key in &impact.removed {
            work::check()?;
            let from = source.read(key)?;
            let to = target_now.read(key)?;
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

/// Reads resources in the order of their keys. The stream read last stays
/// open: all removals of one stream open it once.
struct Originals<'a> {
    game: &'a GameInstance,
    open: Option<(String, StreamFile)>,
    #[cfg(test)]
    opened: usize,
}

impl<'a> Originals<'a> {
    fn of(game: &'a GameInstance) -> Self {
        Self {
            game,
            open: None,
            #[cfg(test)]
            opened: 0,
        }
    }

    fn read(&mut self, key: &ResourceKey) -> Result<Blob> {
        if self
            .open
            .as_ref()
            .is_none_or(|(name, _)| *name != key.stream)
        {
            let s = self
                .game
                .find_stream(&key.stream)
                .ok_or_else(|| gone(key))?;
            self.open = Some((key.stream.clone(), self.game.open_stream(s)?));
            #[cfg(test)]
            {
                self.opened += 1;
            }
        }
        let (_, file) = self.open.as_ref().expect("opened above");
        original(file, key)
    }
}

fn gone(key: &ResourceKey) -> Error {
    invalid(format!("missing or ambiguous removal target: {key}"))
}

fn original(file: &StreamFile, key: &ResourceKey) -> Result<Blob> {
    let bad = || gone(key);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as mini;

    #[test]
    fn many_removals_open_each_stream_once() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path())?;
        let game = GameInstance::open(dir.path())?;
        let mut keys = Vec::new();
        for (s, file) in game.streams().iter().enumerate() {
            let layout = game.open_stream(s)?;
            let resources = &layout.layout().resources;
            keys.extend(
                resources
                    .iter()
                    .map(|r| ResourceKey::new(&file.stream_name(), &r.header)),
            );
        }
        keys.sort();
        assert!(keys.len() > game.streams().len() + 3);
        let mut originals = Originals::of(&game);
        for key in &keys {
            let file = game.open_stream(game.find_stream(&key.stream).unwrap())?;
            let data = file.resource_data(key.find_in(file.layout()).unwrap())?;
            assert_eq!(originals.read(key)?, Blob::of(&data));
        }
        assert_eq!(originals.opened, game.streams().len());
        let mut lost = keys[0].clone();
        lost.ids[3] ^= 1;
        assert!(originals.read(&lost).is_err());
        lost.stream = "gf2/none".into();
        assert!(originals.read(&lost).is_err());
        Ok(())
    }
}
