//! Inspect resources as a launch would compose them, without installing the
//! open project, changing the registry, or touching the game's stream files.
//! Build a new view after changing the workspace or mod selection.

pub mod overlaps;

use std::collections::{BTreeMap, HashSet};

use super::{Choice, Conflict, FoldedPlan, InstalledMod, ModManager, Want, as_chosen};
use crate::game::GameInstance;
use crate::mods;
use crate::project::Project;
use crate::workspace::{Blob, FileKey, PayloadStore, ResourceKey, Workspace};
use crate::{Error, Result, work};

/// The final source of a resource. For a removal it is the layer that
/// removed the resource. A key absent even before edits has no source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Installation,
    /// Snapshot SHA-256.
    Snapshot(String),
    /// Installed mod ID.
    Mod(String),
    /// Project mod ID.
    Project(String),
    Workspace,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// Absent for a missing or removed resource.
    pub data: Option<Vec<u8>>,
    pub origin: Origin,
    /// IDs contributing to the final payload, in load order. A whole
    /// replacement supersedes earlier edits. Includes the project ID.
    pub contributors: Vec<String>,
    /// Overlaps reported by the same checks as the mod manager, including
    /// those settled by a patch.
    pub conflicts: Vec<Conflict>,
    /// The other half the stream writer removed this resource with.
    pub removed_with: Option<ResourceKey>,
}

impl Resolved {
    fn new(data: Option<Vec<u8>>, origin: Origin) -> Self {
        Self {
            data,
            origin,
            contributors: Vec::new(),
            conflicts: Vec::new(),
            removed_with: None,
        }
    }
}

// Do not clone the history, other edits, or file payloads to inspect a
// stream. A tombstone and a resource with zero bytes are different.
struct Direct {
    payloads: PayloadStore,
    edits: BTreeMap<ResourceKey, Option<Blob>>,
}

/// One saved resource state. The view owns the manifests and the plan.
/// Ordinary payloads stay in their stores and are verified on read.
pub struct Layers {
    game: GameInstance,
    manager: Option<ModManager>,
    plan: FoldedPlan,
    conflicts: BTreeMap<ResourceKey, Vec<Conflict>>,
    project: Option<String>,
    direct: Option<Direct>,
    removed_with: BTreeMap<ResourceKey, ResourceKey>,
}

impl Layers {
    /// Installed, enabled mods in registry order, then the open project.
    /// A standalone workspace overrides the final bytes directly. Offline
    /// snapshots already include the effects of any mods at import time.
    pub fn open(
        game: &GameInstance,
        workspace: Option<&Workspace>,
        project: Option<&Project>,
    ) -> Result<Self> {
        Self::prepare(game, workspace, project, None, None)
    }

    /// The mods named by a test profile, in the exact order requested.
    /// An empty list selects the unmodified installation plus the project.
    pub fn with_mods(
        game: &GameInstance,
        workspace: Option<&Workspace>,
        project: Option<&Project>,
        ids: &[String],
    ) -> Result<Self> {
        Self::prepare(game, workspace, project, Some(ids), None)
    }

    /// Use the snapshot instead of the installation's originals for a
    /// selected profile. Only the mod registry and installed mod payloads
    /// come from the installation. This preview does not certify that the
    /// installation matches the snapshot well enough to launch the game.
    pub fn with_snapshot_mods(
        snapshot: &GameInstance,
        workspace: Option<&Workspace>,
        project: Option<&Project>,
        installation: &GameInstance,
        ids: &[String],
    ) -> Result<Self> {
        if !snapshot.is_database()
            || installation.is_database()
            || snapshot.profile() != installation.profile()
        {
            return Err(Error::mod_error(
                "choose a snapshot and an installation of the same game",
            ));
        }
        Self::prepare(snapshot, workspace, project, Some(ids), Some(installation))
    }

    fn prepare(
        game: &GameInstance,
        workspace: Option<&Workspace>,
        project: Option<&Project>,
        ids: Option<&[String]>,
        installation: Option<&GameInstance>,
    ) -> Result<Self> {
        work::check()?;
        let game = game.on_disk();
        if let Some(ws) = workspace {
            ws.check_snapshot(&game)?;
            if ids.is_some()
                && ws
                    .file_changes()
                    .any(|f| matches!(f.key, FileKey::Loose(_)))
            {
                return Err(Error::mod_error(
                    "test profiles cannot stage loose file replacements",
                ));
            }
        }
        if let Some(p) = project {
            let ws =
                workspace.ok_or_else(|| Error::mod_error("the project needs its workspace"))?;
            if ids.is_some()
                && !game.is_database()
                && !p.game_path().is_some_and(|path| {
                    path == game.root()
                        || same_file::is_same_file(path, game.root()).unwrap_or(false)
                })
            {
                return Err(Error::mod_error(
                    "this project belongs to a different game folder",
                ));
            }
            if p.config.game.database_sha256
                != game.database().map_or("", |db| db.snapshot_sha256())
                || p.config.game.profile != game.profile().name
                || p.workspace_dir().is_some_and(|dir| {
                    dir != ws.dir() && !same_file::is_same_file(dir, ws.dir()).unwrap_or(false)
                })
            {
                return Err(Error::mod_error(
                    "the workspace, project and game do not match",
                ));
            }
        }
        let mut manager = None;
        let mut plan = FoldedPlan::default();
        let mut conflicts = BTreeMap::<_, Vec<_>>::new();
        if game.is_database() && installation.is_none() {
            if ids.is_some_and(|mods| !mods.is_empty()) {
                return Err(Error::mod_error(
                    "an offline snapshot has no installed mod registry",
                ));
            }
        } else {
            let mut view = ModManager::open_read_only(installation.unwrap_or(&game))?;
            if game.is_database() {
                // Deployment records describe the installation, never the
                // imported streams. A snapshot is its own complete base.
                view.deployment = Default::default();
            }
            let project_id = project.map(|p| &p.config.project.id);
            if let Some(ids) = ids {
                view.select_layers(ids, project_id)?;
            }
            if let (Some(p), Some(ws)) = (project, workspace) {
                view.preview_project(&game, p, ws, ids.is_some())?;
            }
            if let Some(ids) = ids {
                let draft = project_id.filter(|_| workspace.is_some_and(|ws| !ws.is_empty()));
                if view
                    .mods
                    .iter()
                    .filter(|m| m.enabled)
                    .map(|m| &m.id)
                    .ne(ids.iter().chain(draft))
                {
                    return Err(Error::mod_error(
                        "load order or enabled mods differ from the profile",
                    ));
                }
            }
            work::check()?;
            plan = view.folded_plan(&game, Want::Data, |m| m.enabled && m.problem.is_none())?;
            for conflict in view.conflicts(&game, true)? {
                conflicts
                    .entry(conflict.key.clone())
                    .or_default()
                    .push(conflict);
            }
            manager = Some(view);
        }
        let direct = if manager.is_none() || project.is_none() {
            workspace.map(|ws| Direct {
                payloads: ws.store().clone(),
                edits: ws
                    .changes()
                    .map(|c| (c.key.clone(), (!c.removed).then(|| c.payload.clone())))
                    .collect(),
            })
        } else {
            None
        };
        let mut view = Self {
            game,
            manager,
            plan,
            conflicts,
            direct,
            project: project.map(|p| p.config.project.id.clone()),
            removed_with: BTreeMap::new(),
        };
        view.removed_with = view.paired_removals()?;
        Ok(view)
    }

    fn originals(&self) -> super::Originals<'_> {
        match &self.manager {
            Some(m) => m.originals(&self.game),
            None => super::Originals::new(&self.game, Default::default()),
        }
    }

    /// A later mod may replace one half of a texture while the other
    /// stays removed. Deployment resolves these only after folding.
    fn paired_removals(&self) -> Result<BTreeMap<ResourceKey, ResourceKey>> {
        let mut removed = std::collections::BTreeSet::new();
        for (c, _) in self.plan.changes.values() {
            if c.removed {
                removed.insert(&c.key);
            }
        }
        if let Some(ws) = &self.direct {
            for (key, data) in &ws.edits {
                if data.is_none() {
                    removed.insert(key);
                } else {
                    removed.remove(key);
                }
            }
        }
        let mut originals = self.originals();
        let mut paired = BTreeMap::new();
        for &key in &removed {
            work::check()?;
            if let Some(stream) = originals.stream(&key.stream)?
                && let Some(index) = crate::workspace::remove::removal_half(stream.layout(), key)?
            {
                let other = ResourceKey::new(&key.stream, &stream.layout().resources[index].header);
                if !removed.contains(&other) {
                    paired.insert(other, key.clone());
                }
            }
        }
        Ok(paired)
    }

    /// The immutable bytes before the project's edits and mod registry.
    /// In an installation the original may be in the toolkit's backup.
    pub fn base(&self, key: &ResourceKey) -> Result<Resolved> {
        work::check()?;
        if let Some(bytes) = self.originals().data(key)? {
            let origin = self.game.database().map_or(Origin::Installation, |db| {
                Origin::Snapshot(db.snapshot_sha256().into())
            });
            return Ok(Resolved::new(Some(bytes), origin));
        }
        Ok(Resolved::new(None, Origin::Missing))
    }

    /// Resolve a full placement key. The header and data of a texture,
    /// or the fixed and volatile parts of a model, are independent keys.
    pub fn read(&self, key: &ResourceKey) -> Result<Resolved> {
        work::check()?;
        if let Some(reason) = self.plan.rejected.get(key) {
            return Err(Error::mod_error(reason));
        }
        let requested = key;
        let key = self.removed_with.get(requested).unwrap_or(requested);
        let mut row = if let Some(ws) = &self.direct
            && let Some(data) = ws.edits.get(key)
        {
            let mut row = Resolved::new(
                data.as_ref()
                    .map(|blob| ws.payloads.get(blob))
                    .transpose()?,
                self.project
                    .clone()
                    .map_or(Origin::Workspace, Origin::Project),
            );
            row.contributors.extend(self.project.iter().cloned());
            row
        } else if let Some(manager) = &self.manager
            && let Some((change, index)) = self.plan.changes.get(key)
        {
            let data = (!change.removed)
                .then(|| manager.planned_data(&self.plan, key))
                .transpose()?;
            let indices = self
                .plan
                .folded
                .get(key)
                .map_or(std::slice::from_ref(index), Vec::as_slice);
            self.mod_result(manager, *index, indices, data)
        } else if let Some(manager) = &self.manager
            && let Some(&index) = self.plan.cancelled_additions.get(key)
        {
            // Removing another mod's addition cancels the planned change.
            self.mod_result(manager, index, &[index], None)
        } else {
            self.base(key)?
        };
        row.conflicts = self.conflicts.get(requested).cloned().unwrap_or_default();
        row.removed_with = self.removed_with.get(requested).cloned();
        Ok(row)
    }

    fn mod_result(
        &self,
        manager: &ModManager,
        index: usize,
        contributors: &[usize],
        data: Option<Vec<u8>>,
    ) -> Resolved {
        let id = &manager.mods[index].id;
        let origin = if self.project.as_ref() == Some(id) {
            Origin::Project(id.clone())
        } else {
            Origin::Mod(id.clone())
        };
        let mut row = Resolved::new(data, origin);
        row.contributors = contributors
            .iter()
            .map(|&i| manager.mods[i].id.clone())
            .collect();
        row.contributors.dedup();
        row
    }
}

impl ModManager {
    fn select_layers(&mut self, ids: &[String], project_id: Option<&String>) -> Result<()> {
        let mut seen = HashSet::new();
        for (i, id) in ids.iter().enumerate() {
            if !seen.insert(id) {
                return Err(Error::mod_error(format!("duplicate mod {id}")));
            }
            let at = self.position(id)?;
            let m = &mut self.mods[at];
            if let Some(problem) = &m.problem {
                return Err(Error::mod_error(format!("{id}: {problem}")));
            }
            if m.choice_lost || m.package().native.is_some() || Some(id) == project_id {
                return Err(Error::mod_error(format!(
                    "unavailable or unsupported mod: {id}"
                )));
            }
            m.enabled = true;
            self.mods.swap(i, at);
        }
        // A profile installs into a fresh copy. Each new install is
        // positioned relative only to the mods staged before it.
        for (m, id) in std::mem::take(&mut self.mods).into_iter().zip(ids) {
            work::check()?;
            self.mods.push(m);
            self.place(id);
        }
        Ok(())
    }

    /// Follow the project's overlay installation in memory, including the
    /// chosen variants and the load order rules for a replacement install.
    fn preview_project(
        &mut self,
        game: &GameInstance,
        project: &Project,
        ws: &Workspace,
        profile: bool,
    ) -> Result<()> {
        let mut info = project.mod_info();
        let id = info.id.clone();
        if ws.changes().next().is_none()
            && ws.new_streams().next().is_none()
            && !ws
                .file_changes()
                .any(|f| !matches!(f.key, FileKey::Loose(_)))
        {
            if let Some(m) = self.mods.iter_mut().find(|m| m.id == id) {
                m.enabled = false;
            }
            return Ok(());
        }
        let keys = project.mod_keys(ws)?;
        if !game.is_database() {
            if project.config.base.is_some() {
                mods::add_made_on(&mut info, game, self, ws, keys.as_deref())?;
            } else if !profile {
                // A fresh test profile stages the selected mods without
                // writing them into the installation before the project.
                let suggested = mods::suggested_with(self, game, ws, keys.as_deref(), &id)?;
                mods::add_suggested(&mut info, suggested);
            }
        }
        if profile {
            // Profile staging installs a copied mod or exports it as a zip.
            project.no_open_variant(ws)?;
        } else if project.has_own_workspace() && project.open_variant()?.is_some() {
            info.variants.clear();
        }
        let built = mods::mod_from_workspace(ws, &info, keys.as_deref())?;
        let manifest = built.manifest;
        let before = self.get(&id).filter(|m| m.problem.is_none());
        let (choice, _) = manifest.settle_choice(before.map_or(&Choice::new(), |m| &m.choice));
        let (manifest, package) = as_chosen(manifest, &choice);
        let generated = PayloadStore::staged(ws.dir());
        for data in built.deltas.values() {
            generated.put(data)?;
        }
        self.mods.retain(|m| m.id != id);
        self.mods.push(InstalledMod {
            id: id.clone(),
            enabled: true,
            installed: 0,
            source: "workspace".into(),
            workspace: Some(mods::workspace_folder(ws)),
            manifest,
            choice,
            choice_lost: false,
            problem: None,
            package,
            preview_payloads: Some(Box::new((ws.store().clone(), generated))),
            dir: ws.dir().to_owned(),
        });
        self.place(&id);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
