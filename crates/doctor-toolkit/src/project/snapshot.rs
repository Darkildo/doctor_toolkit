//! Copy built edits to another immutable database. Source files are generated
//! from the resulting bytes, so their bases, manifests and cache belong to
//! the destination. The source project is only ever opened for reading.
pub(super) mod pairs;
mod publication;
pub use publication::Publication;
mod staging;
pub use staging::{Leftover, leftovers};
use staging::{PROJECT, Staging};
mod structure;
pub use structure::{Link, Structure};

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::{CreateOptions, Folder, Project, ProjectConfig, document::WORKSPACE_DIR};
use crate::game::GameInstance;
use crate::resource::{
    mesh::{TYPE_MESH, TYPE_MESH_VOLATILE},
    texture::{TYPE_TG4D, TYPE_TG4H},
};
use crate::workspace::{
    Blob, Change, NewSource, ResourceEdit, ResourceKey, Source, SourceText, SourcedChange,
    Workspace,
};
use crate::{Error, Result, atomic, work};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    SameBase,
    AlreadyPresent,
    ChangedBase,
    Moved,
    Missing,
    Ambiguous,
    /// The target has one half of the texture or mesh, or both without a
    /// clear pair.
    IncompletePair,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Copy,
    /// Explicit placement selected by its full key, never a row number.
    At(ResourceKey),
    Skip,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Placement {
    pub key: ResourceKey,
    pub base: Blob,
    pub partner: Option<(ResourceKey, Blob)>,
    pub content: Match,
    position: (usize, usize),
    second: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    /// An unchanged companion is represented by its original bytes.
    pub partner: Option<Change>,
    pub placements: Vec<Placement>,
    pub change: Change,
    pub status: Match,
    pub destination: Option<ResourceKey>,
    pub base: Option<Blob>,
    /// Other streams with the same type and identifiers. Never edited implicitly.
    pub other_streams: usize,
}

impl Row {
    pub fn placement(&self, decision: &Decision) -> Option<&Placement> {
        let key = match decision {
            Decision::At(key) => key,
            Decision::Copy => self.destination.as_ref()?,
            Decision::Skip => return None,
        };
        self.placements.iter().find(|p| p.key == *key)
    }

    /// `other_half`: some stream of the target has the partner.
    fn finish(&mut self, other_half: bool) {
        let exact = self.placements.iter().find(|p| p.key == self.change.key);
        let selected = exact.or(match self.placements.as_slice() {
            [p] if self.other_streams == 1 => Some(p),
            _ => None,
        });
        if let Some(place) = selected {
            self.destination = Some(place.key.clone());
            self.base = Some(place.base.clone());
            self.other_streams -= 1;
            self.status = if place.key != self.change.key {
                Match::Moved
            } else {
                place.content
            };
        } else if pairs::paired(&self.change.key)
            && self.placements.is_empty()
            && (self.other_streams > 0 || other_half)
        {
            self.status = Match::IncompletePair;
        } else if self.other_streams > 0 {
            self.status = Match::Ambiguous;
        }
    }

    fn parts<'a>(
        &'a self,
        place: &'a Placement,
    ) -> impl Iterator<Item = (&'a Change, &'a ResourceKey, usize)> {
        std::iter::once((&self.change, &place.key, place.position.1)).chain(
            self.partner
                .as_ref()
                .zip(place.partner.as_ref())
                .zip(place.second)
                .map(|((part, (key, _)), r)| (part, key, r)),
        )
    }

    pub fn default_decision(&self) -> Option<Decision> {
        match self.status {
            Match::SameBase | Match::AlreadyPresent => Some(Decision::Copy),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Transfer {
    root: PathBuf,
    config: ProjectConfig,
    folders: Vec<Folder>,
    source: PathBuf,
    target: PathBuf,
    fingerprint: String,
    head: usize,
    texts: Vec<SourceText>,
    rows: Vec<Row>,
    structure: Structure,
    selection: BTreeMap<usize, BTreeSet<usize>>,
    unavailable: Vec<ResourceKey>,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

fn canonical(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path).map_err(|e| Error::io(path, e))
}

impl Transfer {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
    pub fn structure(&self) -> &Structure {
        &self.structure
    }

    pub fn project(&self) -> &ProjectConfig {
        &self.config
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Original source placements that cannot be regenerated in place.
    pub fn unavailable(&self) -> &[ResourceKey] {
        &self.unavailable
    }

    pub fn preview(root: &Path, target: &GameInstance) -> Result<Self> {
        Ok(Self::read(root, target)?.0)
    }

    fn read(root: &Path, target: &GameInstance) -> Result<(Self, Workspace, GameInstance)> {
        work::check()?;
        let root = canonical(root)?;
        let db = target
            .database()
            .ok_or_else(|| invalid("choose a database snapshot"))?;
        db.check_output(&root)?;
        let project = Project::open(&root)?;
        let config = &project.config;
        if target.has_staged()
            || config.game.database_sha256.is_empty()
            || config.game.database_sha256 == db.snapshot_sha256()
            || config.base.is_some()
            || !config.variants.is_empty()
        {
            return Err(invalid(
                "choose two different snapshots and a project without base mods or variants",
            ));
        }
        let source = project.game(None)?;
        if source.profile() != target.profile() || config.game.profile != target.profile().name {
            return Err(invalid("incompatible game profiles"));
        }
        let dir = super::paths::inside(&root, WORKSPACE_DIR)?;
        if !Workspace::exists(&dir) {
            return Err(invalid("build the project before transferring it"));
        }
        let ws = Workspace::open_read_only(dir)?;
        ws.check_snapshot(&source)?;
        if ws.is_empty()
            || ws.file_changes().next().is_some()
            || ws.sources().any(|s| {
                ws.change(&s.key)
                    .is_none_or(|c| c.payload.sha256 != s.compiled)
            })
        {
            return Err(invalid(
                "build the project and resolve loose files or mismatched script text before transfer",
            ));
        }
        if let Some(reason) = project.unbuilt_read_only(&ws)?.first() {
            return Err(invalid(format!("build the project first: {reason}")));
        }
        let mut plan = Self {
            root,
            config: project.config,
            folders: project.folders,
            source: canonical(source.root())?,
            target: canonical(db.root())?,
            fingerprint: db.snapshot_sha256().into(),
            head: ws.head(),
            texts: ws.sources().cloned().collect(),
            rows: pairs::changes(&ws, &source)?,
            structure: Structure::preview(&ws, &source, target)?,
            selection: BTreeMap::new(),
            unavailable: Vec::new(),
        };
        plan.resolve(target)?;
        Ok((plan, ws, source))
    }

    fn resolve(&mut self, game: &GameInstance) -> Result<()> {
        let task = work::current().unwrap_or_default();
        task.stage(work::Stage::Checking, game.streams().len());
        let (index, errors) = game.build_index(|_| task.advance());
        work::check()?;
        if let Some((_, e)) = errors.into_iter().next() {
            return Err(e);
        }
        let structural: HashSet<_> = self
            .structure
            .added
            .iter()
            .map(|c| &c.key)
            .chain(&self.structure.affected)
            .collect();
        let original: HashSet<_> = self
            .folders
            .iter()
            .flat_map(|f| &f.manifest.resources)
            .flat_map(|e| &e.keys)
            .filter(|key| !structural.contains(key))
            .collect();
        let wanted: HashSet<_> = self
            .rows
            .iter()
            .map(|row| (row.change.key.type_id, row.change.key.ids))
            .collect();
        let half = |row: &Row| row.partner.as_ref().map(|p| (p.key.type_id, p.key.ids));
        let mut halves: HashMap<_, bool> = self
            .rows
            .iter()
            .filter_map(half)
            .map(|id| (id, false))
            .collect();
        let mut positions = HashMap::<_, Vec<_>>::new();
        let mut streams = HashMap::<_, Vec<_>>::new();
        for group in index.entries.chunk_by(|a, b| a.stream == b.stream) {
            work::check()?;
            let s = group[0].stream as usize;
            let name = game.streams()[s].stream_name();
            for entry in group {
                let id = (entry.header.type_id, entry.header.ids);
                if let Some(found) = halves.get_mut(&id) {
                    *found = true;
                }
                if original.is_empty() && !wanted.contains(&id) {
                    continue;
                }
                let key = ResourceKey::new(&name, &entry.header);
                if wanted.contains(&id) {
                    streams.entry(id).or_default().push(key.clone());
                } else if !original.contains(&key) {
                    continue;
                }
                positions
                    .entry(key)
                    .or_default()
                    .push((s, entry.resource as usize));
            }
        }
        for key in original {
            if let Some(&[(s, r)]) = positions.get(key).map(Vec::as_slice) {
                self.selection.entry(s).or_default().insert(r);
            } else {
                self.unavailable.push(key.clone());
            }
        }
        self.unavailable.sort();
        let mut by_stream = BTreeMap::<_, Vec<_>>::new();
        for (i, row) in self.rows.iter_mut().enumerate() {
            let key = &row.change.key;
            let Some(candidates) = streams.get(&(key.type_id, key.ids)) else {
                continue;
            };
            row.other_streams = candidates.len();
            for candidate in candidates {
                if let &[(s, r)] = positions[candidate].as_slice() {
                    by_stream.entry(s).or_default().push((i, r));
                }
            }
        }
        work::stage(work::Stage::Checking, by_stream.len());
        for (s, rows) in by_stream {
            work::check()?;
            let file = game.open_stream(s)?;
            let name = game.streams()[s].stream_name();
            for (i, r) in rows {
                let row = &mut self.rows[i];
                let key = ResourceKey::new(&name, &file.layout().resources[r].header);
                let mut second = None;
                let mut partner = None;
                let mut unchanged = true;
                let mut present = true;
                if pairs::paired(&key) {
                    let Some(part) = &row.partner else {
                        continue;
                    };
                    let Some((other, at)) = pairs::other(file.layout(), &key, r) else {
                        continue;
                    };
                    if !part.key.matches(&file.layout().resources[at].header) {
                        continue;
                    }
                    let data = Blob::of(&file.resource_data(at)?);
                    unchanged = &data == part.made_on();
                    present = data == part.payload;
                    partner = Some((other, data));
                    second = Some(at);
                }
                let base = Blob::of(&file.resource_data(r)?);
                let content = if present && base == row.change.payload {
                    Match::AlreadyPresent
                } else if unchanged && &base == row.change.made_on() {
                    Match::SameBase
                } else {
                    Match::ChangedBase
                };
                row.placements.push(Placement {
                    key,
                    base,
                    partner,
                    content,
                    position: (s, r),
                    second,
                });
            }
            work::advance();
        }
        for row in &mut self.rows {
            let other_half = half(row).is_some_and(|id| halves[&id]);
            row.finish(other_half);
        }
        Ok(())
    }

    /// Reject incomplete decisions and many-to-one remaps even if the UI
    /// allowed the same target to be selected twice.
    pub fn validate(&self, choices: &[Option<Decision>]) -> Result<()> {
        if choices.len() != self.rows.len() || choices.contains(&None) {
            return Err(invalid("resolve every conflict first"));
        }
        if let Some(why) = &self.structure.conflict {
            return Err(invalid(why));
        }
        let mut taken: HashSet<_> = self
            .structure
            .affected
            .iter()
            .chain(self.structure.added.iter().map(|c| &c.key))
            .collect();
        for (row, choice) in self.rows.iter().zip(choices) {
            let Some(decision) = choice else {
                return Err(invalid("missing decision"));
            };
            if decision == &Decision::Skip {
                continue;
            }
            let place = row
                .placement(decision)
                .ok_or_else(|| invalid("no unique destination"))?;
            for (_, key, _) in row.parts(place) {
                if !taken.insert(key) {
                    return Err(invalid("two edits target the same resource"));
                }
            }
        }
        if taken.is_empty() && self.structure.is_empty() {
            return Err(invalid("select at least one edit"));
        }
        Ok(())
    }

    /// Reopen both snapshots and compare the saved state to the preview.
    /// All writes before the final rename are confined to a temporary sibling.
    pub fn apply(&self, choices: &[Option<Decision>], out: &Path) -> Result<Project> {
        let (staging, _, out) = self.stage(choices, out)?;
        publish(&staging.path().join(PROJECT), out)
    }

    fn stage(
        &self,
        choices: &[Option<Decision>],
        out: &Path,
    ) -> Result<(Staging, GameInstance, PathBuf)> {
        self.validate(choices)?;
        let target = GameInstance::open_database(&self.target)?;
        let (fresh, ws, source) = Self::read(&self.root, &target)?;
        if fresh != *self {
            return Err(invalid("project or snapshot changed, preview again"));
        }
        let out = destination(out, &source, &target)?;
        let parent = out.parent().unwrap();
        let staging = Staging::new(parent)?;
        let copy = staging.path().join(PROJECT);
        work::on_copy(|| fresh.write(&ws, choices, &source, &target, &copy))?;
        Ok((staging, target, out))
    }

    fn write(
        mut self,
        ws: &Workspace,
        choices: &[Option<Decision>],
        source: &GameInstance,
        game: &GameInstance,
        root: &Path,
    ) -> Result<()> {
        let mut edits = BTreeMap::<_, Vec<_>>::new();
        let mut sources = Vec::new();
        for (row, choice) in self.rows.iter().zip(choices) {
            work::check()?;
            let Some(place) = choice.as_ref().and_then(|d| row.placement(d)) else {
                continue;
            };
            let s = place.position.0;
            for (change, key, r) in row.parts(place) {
                let data = pairs::source_data(ws, source, change)?;
                if let Source::Of(text) = ws.source_for(&change.key, &data)? {
                    sources.push(NewSource::new(key.clone(), text.as_bytes(), &data));
                }
                edits.entry(s).or_default().push(ResourceEdit {
                    index: r,
                    data,
                    storage: change.storage,
                });
                self.selection.entry(s).or_default().insert(r);
            }
        }
        let dir = root.with_file_name(WORKSPACE_DIR);
        let mut copy = Workspace::for_project(game, &dir)?;
        copy.change_with_sources(
            game,
            "Transfer to snapshot",
            &SourcedChange {
                edits: edits.into_iter().collect(),
                sources,
                ..Default::default()
            },
        )?;
        self.structure.write(ws, game, &mut copy)?;
        let options = CreateOptions {
            name: self.config.project.name.clone(),
            id: Some(self.config.project.id.clone()),
            author: self.config.project.author.clone(),
            settings: self.config.build.clone(),
            selection: self
                .selection
                .into_iter()
                .map(|(s, ids)| (s, ids.into_iter().collect()))
                .collect(),
        };
        // Rayon workers do not inherit thread-local work. Pass the same
        // progress counter and cancellation flag through the exporter.
        let task = work::current().unwrap_or_default();
        task.stage(work::Stage::Building, 0);
        let (project, _) = super::create_with(
            game,
            &copy,
            None,
            root,
            &options,
            &super::workspace_additions(&copy),
            &|done, total| task.set(done, total),
            task.flag(),
        )?;
        task.check()?;
        task.stage(work::Stage::Checking, 0);
        self.config.game = super::config::GameInfo {
            language: self.config.game.language,
            ..project.config.game
        };
        self.config.write(root)?;
        if copy.is_saved() {
            drop(copy);
            atomic::rename_dir(&dir, &root.join(WORKSPACE_DIR)).map_err(|e| Error::io(&dir, e))?;
        }
        let project = Project::open(root)?;
        let result = project.workspace(game)?;
        if let Some(reason) = project.unbuilt(&result)?.first() {
            return Err(invalid(format!(
                "could not regenerate source files: {reason}"
            )));
        }
        Ok(())
    }
}

fn destination(out: &Path, source: &GameInstance, target: &GameInstance) -> Result<PathBuf> {
    let parent = canonical(
        out.parent()
            .ok_or_else(|| invalid("choose a project folder"))?,
    )?;
    let out = parent.join(
        out.file_name()
            .ok_or_else(|| invalid("choose a project name"))?,
    );
    for game in [source, target] {
        game.database().unwrap().check_output(&parent)?;
    }
    if parent.ancestors().any(Project::exists) {
        return Err(invalid("choose a folder outside existing projects"));
    }
    check_new(&out)?;
    Ok(out)
}

fn check_new(out: &Path) -> Result<()> {
    match fs::symlink_metadata(out) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(out, e)),
        Ok(_) => Err(invalid("destination already exists")),
    }
}

fn publish(copy: &Path, out: PathBuf) -> Result<Project> {
    check_new(&out)?;
    work::no_return()?;
    atomic::rename_dir(copy, &out).map_err(|e| Error::io(&out, e))?;
    Project::open(super::paths::plain_path(out))
}

#[cfg(test)]
mod tests;
