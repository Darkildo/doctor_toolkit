//! Apply a reviewed selection only to a newly made physical copy.
//! The caller owns the temporary directory and the launch lifetime.
use std::fs;
use std::path::{Path, PathBuf};

use super::{TestProfile, invalid};
use crate::{
    Error, Result,
    game::GameInstance,
    mods::{
        ModManager,
        layers::Layers,
        manager::{ModApplyOptions, Payloads},
    },
    project::{Project, ProjectConfig},
    work,
    workspace::{FileKey, Manifest, Workspace, store::sha256_hex},
};
use tempfile::TempDir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableMod {
    pub id: String,
    pub name: String,
    pub version: String,
    pub available: bool,
    pub enabled: bool,
}

impl TestProfile {
    /// Metadata only. Opening a mod registry here must never repair an
    /// interrupted update or acquire a writer lock on the installed game.
    pub fn available_mods(&self, project_id: &str) -> Result<Vec<AvailableMod>> {
        let game = GameInstance::open(&self.installation)?;
        let manager = ModManager::open_read_only(&game)?;
        Ok(manager
            .mods()
            .iter()
            .filter(|m| m.id != project_id)
            .map(|m| AvailableMod {
                id: m.id.clone(),
                name: m.manifest.name.clone(),
                version: m.manifest.version.clone(),
                available: m.problem.is_none() && !m.choice_lost && m.package().native.is_none(),
                enabled: m.enabled,
            })
            .collect())
    }
}

#[derive(Debug, PartialEq)]
pub struct Review {
    pub(super) project: PathBuf,
    pub(super) config: ProjectConfig,
    pub(super) source: PathBuf,
    pub(super) installation: PathBuf,
    profile: TestProfile,
    pub(super) state: Manifest,
    pub(super) mods: Vec<String>,
}

fn canonical(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path).map_err(|e| Error::io(path, e))
}

impl Review {
    /// Verify the actual saved state before spending time copying the game.
    pub fn read(project: &Project, profile: &TestProfile) -> Result<Self> {
        let current = Project::open(project.root())?;
        if current.config != project.config {
            return Err(invalid("project settings changed, reopen the project"));
        }
        let (review, ws, source, _) = Self::inputs(&current, profile)?;
        // Dependency constraints can reorder a selection that looks valid
        // in isolation. Run the inspector's composition before copying the
        // installation. Staging still verifies the actual installed order.
        if source.is_database() {
            let game = GameInstance::open(&profile.installation)?;
            Layers::with_snapshot_mods(&source, Some(&ws), Some(&current), &game, &profile.mods)?;
        } else {
            Layers::with_mods(&source, Some(&ws), Some(&current), &profile.mods)?;
        }
        Ok(review)
    }

    fn inputs(
        project: &Project,
        profile: &TestProfile,
    ) -> Result<(Self, Workspace, GameInstance, ModManager)> {
        work::check()?;
        profile.validate()?;
        let source = project.game(None)?;
        let install = GameInstance::open(&profile.installation)?;
        if crate::play::find_executable(install.root()).is_none() {
            return Err(invalid("choose an installed game with the executable"));
        }
        let source_path = canonical(source.root())?;
        let installation = canonical(install.root())?;
        if !source.is_database() && installation != source_path {
            return Err(invalid("this project belongs to a different game folder"));
        }
        if let Some(stream) = profile.start.streams.first()
            && !crate::play::start::level_streams(&source).contains(stream)
        {
            return Err(invalid(format!("unknown level {stream}")));
        }
        let dir = project
            .workspace_dir()
            .ok_or_else(|| invalid("project has no private workspace"))?;
        let ws = if Workspace::exists(&dir) {
            let ws = Workspace::open_read_only(&dir)?;
            ws.check_snapshot(&source)?;
            ws
        } else {
            project.workspace(&source)?
        };
        project.no_open_variant(&ws)?;
        if ws
            .file_changes()
            .any(|c| matches!(c.key, FileKey::Loose(_)))
        {
            return Err(invalid(
                "test profiles cannot stage loose file replacements",
            ));
        }
        if let Some(reason) = project.unbuilt_read_only(&ws)?.first() {
            return Err(invalid(format!(
                "build the project before testing: {reason}"
            )));
        }
        let manager = ModManager::open_read_only(&install)?;
        let mut mods = Vec::new();
        for id in &profile.mods {
            let item = manager
                .get(id)
                .ok_or_else(|| invalid(format!("missing mod {id}")))?;
            if item.problem.is_some()
                || item.choice_lost
                || item.package().native.is_some()
                || id == &project.config.project.id
            {
                return Err(invalid(format!("unavailable or unsupported mod: {id}")));
            }
            let bytes = serde_json::to_vec(&(item.package(), &item.choice))
                .map_err(|e| invalid(e.to_string()))?;
            mods.push(sha256_hex(&bytes));
        }
        let preview = Self {
            project: canonical(project.root())?,
            config: project.config.clone(),
            source: source_path,
            installation,
            profile: profile.clone(),
            state: ws.manifest().clone(),
            mods,
        };
        Ok((preview, ws, source, manager))
    }

    pub fn profile(&self) -> &TestProfile {
        &self.profile
    }

    /// The caller must pass the fresh temporary game copy, with no tool
    /// files or links. No path in the profile becomes a write destination.
    pub fn stage(&self, copy: &TempDir) -> Result<()> {
        work::on_copy(|| self.write(copy.path()))
    }

    fn write(&self, root: &Path) -> Result<()> {
        let project = Project::open(&self.project)?;
        let (current, ws, source, manager) = Self::inputs(&project, &self.profile)?;
        if current != *self {
            return Err(invalid("test inputs changed after review"));
        }
        let path = canonical(root)?;
        if path.starts_with(&self.installation) || path.starts_with(&self.project) {
            return Err(invalid(
                "choose a temporary folder outside the game and project",
            ));
        }
        check_copy(root)?;
        if let Some(db) = source.database() {
            db.check_output(root)?;
            let report = db.compare_installation(root)?;
            if !report.compatible() {
                let examples = report
                    .missing
                    .iter()
                    .chain(&report.changed)
                    .chain(&report.extra)
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(invalid(format!(
                    "game copy differs from snapshot ({} missing, {} changed, {} extra): {examples}",
                    report.missing.len(),
                    report.changed.len(),
                    report.extra.len()
                )));
            }
        }
        let staged = GameInstance::open(root)?;
        let mut mods = ModManager::open(&staged)?;
        let staging = tempfile::tempdir_in(root).map_err(|e| Error::io(root, e))?;
        let zip = staging.path().join("input.zip");
        for id in &self.profile.mods {
            work::check()?;
            manager.export(id, &zip)?;
            let wanted = &manager.get(id).unwrap().choice;
            mods.install_file_with(&staged, &zip, true, wanted)?;
            fs::remove_file(&zip).map_err(|e| Error::io(&zip, e))?;
        }
        if !ws.is_empty() {
            if source.is_database() {
                project.build_mod_on(&source, &ws, &zip, None)?;
                mods.install_file(&staged, &zip, true)?;
            } else {
                project.install_into(&staged, &mut mods, &ws, Payloads::Copied)?;
            }
        }
        drop(staging);
        let mut order = self.profile.mods.clone();
        if !ws.is_empty() {
            order.push(project.config.project.id.clone());
        }
        if mods
            .mods()
            .iter()
            .filter(|m| m.enabled)
            .map(|m| &m.id)
            .ne(order.iter())
        {
            return Err(invalid(
                "load order or enabled mods differ from the profile",
            ));
        }
        if !order.is_empty() {
            mods.apply(&staged, ModApplyOptions::default())?;
        }
        work::check()?;
        if !self.profile.start.is_empty() {
            let options = &self.profile.start;
            if let Some(stream) = options.streams.first() {
                let active = GameInstance::open(root)?;
                if active.find_stream(stream).is_none() {
                    return Err(invalid(format!("missing level {stream}")));
                }
                if let Some(spawn) = &options.spawn {
                    let wanted = crate::play::start::spawn_arg(spawn)?;
                    if !crate::play::start::spawn_points(&active, stream)?
                        .iter()
                        .any(|p| p.arg() == wanted)
                    {
                        return Err(invalid(format!("missing spawn {spawn}")));
                    }
                }
            }
            crate::atomic::write(
                &root.join(crate::play::start::CMD_FILE),
                options.cmd_txt()?.as_bytes(),
            )?;
        }
        work::check()
    }
}

// The inventory already makes physical copies. Refuse accidental overlay
// inputs, including directory junctions, before opening the writable manager.
fn check_copy(root: &Path) -> Result<()> {
    for name in ["_doctor_toolkit", "scripts", crate::play::start::CMD_FILE] {
        let path = root.join(name);
        if path.try_exists().map_err(|e| Error::io(&path, e))? {
            return Err(invalid(
                "test profiles need a fresh copy without scripts or settings",
            ));
        }
    }
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        work::check()?;
        for entry in fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
            let path = entry.map_err(|e| Error::io(&dir, e))?.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| Error::io(&path, e))?;
            #[cfg(windows)]
            let linked = std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0
                || (meta.is_file()
                    && fs::File::open(&path)
                        .and_then(winapi_util::file::information)
                        .map_err(|e| Error::io(&path, e))?
                        .number_of_links()
                        > 1);
            #[cfg(unix)]
            let linked = meta.is_file() && std::os::unix::fs::MetadataExt::nlink(&meta) > 1;
            #[cfg(not(any(unix, windows)))]
            let linked = false;
            if linked || (!meta.is_file() && !meta.is_dir()) {
                return Err(invalid(format!("not a physical copy: {}", path.display())));
            }
            if meta.is_dir() {
                dirs.push(path);
            }
        }
    }
    Ok(())
}
