//! A preview belongs to one source project and workspace revision. Its
//! build uses the normal cookers but never publishes a partially cooked set.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use super::super::{
    BuildOptions, BuildReport, EntryState, EntryStatus, Kind, Project, ProjectStatus, cache,
    create, paths,
};
use crate::{
    Error, Result,
    game::GameInstance,
    navigation::GameIndex,
    work,
    workspace::{ResourceKey, Workspace, store::sha256_hex},
};

#[derive(Debug, Clone)]
pub struct Review {
    project: Arc<Project>,
    workspace: PathBuf,
    head: usize,
    entries: Arc<[ReviewedEntry]>,
    included: BTreeSet<String>,
    pub indexed: bool,
}

#[derive(Debug)]
pub struct ReviewedEntry {
    pub id: String,
    pub keys: Vec<ResourceKey>,
    pub related: Vec<ResourceKey>,
    pub changes: Vec<TextChange>,
    status: EntryStatus,
}

#[derive(Debug)]
pub struct TextChange {
    pub file: String,
    pub line: usize,
    pub before: String,
    pub after: String,
    pub truncated: bool,
    pub details: super::Details,
}

fn stale() -> Error {
    Error::InvalidArgument("project files or workspace changed since preview; review again".into())
}

fn read(root: &Path, file: &str) -> Result<Vec<u8>> {
    let path = paths::inside(root, file)?;
    let len = std::fs::metadata(&path)
        .map_err(|e| Error::io(&path, e))?
        .len();
    if len > 128 << 20 {
        return Err(Error::InvalidArgument(format!(
            "{file}: logic source too large"
        )));
    }
    std::fs::read(&path).map_err(|e| Error::io(&path, e))
}

// Strip common lines without building an array proportional to a large
// SimGroup. Bound the text kept per file and mark any clipped preview.
fn diff(file: String, old: &[u8], new: &[u8], budget: &mut usize) -> Option<TextChange> {
    if old == new {
        return None;
    }
    let old = String::from_utf8_lossy(old);
    let new = String::from_utf8_lossy(new);
    let common = old
        .split_inclusive('\n')
        .zip(new.split_inclusive('\n'))
        .take_while(|(a, b)| a == b)
        .count();
    let mut truncated = false;
    let mut excerpt = |text: &str| {
        let mut lines = text.split_inclusive('\n').skip(common);
        let mut content = String::new();
        for row in lines.by_ref().take(16) {
            content.extend(row.chars().take(256));
            if row.chars().nth(256).is_some() {
                content.push_str("…\n");
                truncated = true;
            }
        }
        truncated |= lines.next().is_some();
        content
    };
    Some(TextChange {
        details: super::diff::details(&file, &old, &new, budget),
        file,
        line: common + 1,
        before: excerpt(&old),
        after: excerpt(&new),
        truncated,
    })
}

fn targets(status: &ProjectStatus) -> Result<Vec<&EntryStatus>> {
    let mut entries = Vec::new();
    for row in &status.entries {
        if matches!(
            row.state,
            EntryState::Missing(_) | EntryState::Conflict | EntryState::Removed
        ) || (row.needs_build()
            && !matches!(
                row.kind,
                Kind::Logic | Kind::Strings | Kind::Script | Kind::Document
            ))
        {
            return Err(Error::InvalidArgument(format!(
                "{}: {}. Review in the Project tab",
                row.id,
                row.state.label()
            )));
        }
        if row.needs_build() {
            entries.push(row);
        }
    }
    if status.to_build() != entries.len() {
        return Err(Error::InvalidArgument(
            "review stream changes and removals in the Project tab".into(),
        ));
    }
    Ok(entries)
}

impl Review {
    pub fn root(&self) -> &Path {
        self.project.root()
    }

    pub fn entries(&self) -> &[ReviewedEntry] {
        &self.entries
    }

    /// Exact entry IDs, never a path prefix. A shared entry is indivisible.
    pub fn includes(&self, id: &str) -> bool {
        self.included.contains(id)
    }

    pub fn included_count(&self) -> usize {
        self.included.len()
    }

    pub fn select(&mut self, index: usize, include: bool) {
        if let Some(row) = self.entries.get(index) {
            if include {
                self.included.insert(row.id.clone());
            } else {
                self.included.remove(&row.id);
            }
        }
    }

    pub fn select_all(&mut self, include: bool) {
        self.included.clear();
        if include {
            self.included
                .extend(self.entries.iter().map(|row| row.id.clone()));
        }
    }

    // Do not split placements or known references between changed rows.
    // Unknown relationships are possible even when an index is loaded.
    fn check_selection(&self) -> Result<()> {
        if self.included.is_empty() {
            return Err(Error::InvalidArgument("select at least one entry".into()));
        }
        if self.included.len() == self.entries.len() {
            return Ok(());
        }
        let skipped = self
            .entries
            .iter()
            .filter(|row| !self.includes(&row.id))
            .flat_map(|row| row.keys.iter().map(|key| (key, &row.id)))
            .collect::<BTreeMap<_, _>>();
        for row in self.entries.iter().filter(|row| self.includes(&row.id)) {
            if let Some(other) = row
                .keys
                .iter()
                .chain(&row.related)
                .find_map(|k| skipped.get(k))
            {
                return Err(Error::InvalidArgument(format!(
                    "select related entries together: {} and {other}",
                    row.id
                )));
            }
        }
        Ok(())
    }

    /// Compare changed inputs to the workspace version, or the game version
    /// before the first build. No workspace, manifest or cache writes.
    pub fn prepare(
        project: Project,
        game: &GameInstance,
        ws: &Workspace,
        index: Option<&GameIndex>,
    ) -> Result<Self> {
        project.check_snapshot(game)?;
        ws.check_snapshot(game)?;
        if project.open_variant_of(ws).is_some() {
            return Err(Error::InvalidArgument(
                "close the open variant before building sources".into(),
            ));
        }
        let status = project.status_read_only(ws)?;
        let mut entries = Vec::new();
        let mut detail_budget = 8 << 20;
        {
            let lookup = project
                .entries()
                .map(|(id, e, dir)| (id, (e, dir)))
                .collect::<BTreeMap<_, _>>();
            for row in targets(&status)? {
                work::check()?;
                let &(entry, dir) = lookup.get(&row.id).ok_or_else(stale)?;
                let (baseline, _) = create::export_entry(
                    game,
                    ws,
                    project.root(),
                    dir,
                    entry,
                    &project.config,
                    None,
                    None,
                )?;
                let mut changes = Vec::new();
                for file in entry
                    .files
                    .iter()
                    .map(|f| format!("{dir}/{f}"))
                    .chain(row.patch.iter().cloned())
                {
                    let before = baseline.contents(&file).unwrap_or_default();
                    let after = read(project.root(), &file)?;
                    if let Some(change) = diff(file, before, &after, &mut detail_budget) {
                        changes.push(change);
                    }
                }
                let mut related = std::collections::BTreeSet::new();
                if let Some(index) = index {
                    for id in entry.keys.iter().filter_map(|k| index.find_key(k)) {
                        for other in index
                            .uses(id)
                            .flat_map(|(_, ids)| ids.iter())
                            .chain(index.used_by(id).iter().map(|(r, _)| r))
                        {
                            related.insert(index.key(*other));
                        }
                    }
                }
                entries.push(ReviewedEntry {
                    id: row.id.clone(),
                    keys: entry.keys.clone(),
                    related: related.into_iter().collect(),
                    changes,
                    status: row.clone(),
                });
            }
        }
        let review = Self {
            project: Arc::new(project),
            workspace: ws.dir().into(),
            head: ws.head(),
            included: entries.iter().map(|row| row.id.clone()).collect(),
            entries: entries.into(),
            indexed: index.is_some(),
        };
        review.verify_inputs()?;
        Ok(review)
    }

    /// Publish only the revision shown. Failed conversion, stale preview and
    /// cancellation unwind the entire workspace batch, including successful rows.
    pub fn build(&self, game: &GameInstance, ws: &mut Workspace) -> Result<BuildReport> {
        self.check_selection()?;
        if self.workspace != ws.dir() || self.head != ws.head() || self.entries.is_empty() {
            return Err(stale());
        }
        let project = Project::open(self.project.root())?;
        if self.project.config != project.config
            || self.project.folders != project.folders
            || project.open_variant_of(ws).is_some()
        {
            return Err(stale());
        }
        project.check_snapshot(game)?;
        ws.check_snapshot(game)?;
        self.verify_inputs()?;
        ws.begin_batch()?;
        match project.build_entries(game, ws, &BuildOptions::default(), Some(self)) {
            Ok(report) => {
                ws.end_batch()?;
                Ok(report)
            }
            Err(error) => {
                ws.cancel_batch();
                Err(error)
            }
        }
    }

    /// Commit the selected build first. A ZIP error is a separate outcome:
    /// the editor must refresh its view of the committed workspace either way.
    pub fn build_zip(
        &self,
        game: &GameInstance,
        ws: &mut Workspace,
        out: &Path,
    ) -> Result<(BuildReport, Result<crate::mods::BuildReport>)> {
        self.check_destination(game, out)?;
        let report = self.build(game, ws)?;
        let archive = self.export(game, ws, out, &report);
        Ok((report, archive))
    }

    fn check_destination(&self, game: &GameInstance, out: &Path) -> Result<()> {
        if let Some(db) = game.database() {
            db.check_output(out)?;
        }
        let parent = out.parent().ok_or_else(stale)?;
        let real = parent.canonicalize().map_err(|e| Error::io(parent, e))?;
        for dir in [self.root(), self.workspace.as_path(), game.root()] {
            // The first successful build creates the workspace. Its absent
            // directory cannot contain the existing destination parent.
            let folder = match dir.canonicalize() {
                Ok(folder) => folder,
                Err(e) if dir == self.workspace && e.kind() == std::io::ErrorKind::NotFound => {
                    continue;
                }
                Err(e) => return Err(Error::io(dir, e)),
            };
            if real.starts_with(folder) {
                return Err(Error::InvalidArgument(
                    "export outside the game, project and workspace folders".into(),
                ));
            }
        }
        if !matches!(out.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
            || !out
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            return Err(Error::InvalidArgument("choose a new .zip file".into()));
        }
        Ok(())
    }

    fn export(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        out: &Path,
        report: &BuildReport,
    ) -> Result<crate::mods::BuildReport> {
        self.check_destination(game, out)?;
        let keys: BTreeSet<_> = report
            .built
            .iter()
            .flat_map(|row| row.changed.iter())
            .filter(|key| ws.change(key).is_some())
            .cloned()
            .collect();
        if keys.is_empty() {
            return Err(Error::InvalidArgument(
                "no selected changes remain to export".into(),
            ));
        }
        let keys: Vec<_> = keys.into_iter().collect();
        let mut info = self.project.mod_info();
        self.project
            .add_mod_dependencies(&mut info, game, ws, Some(&keys))?;
        crate::mods::build_from_workspace(ws, &info, Some(&keys), None, out)
    }

    pub(in crate::project) fn validate(&self, status: &ProjectStatus) -> Result<()> {
        if !targets(status)?
            .into_iter()
            .eq(self.entries.iter().map(|e| &e.status))
        {
            return Err(stale());
        }
        Ok(())
    }

    pub(in crate::project) fn verify_inputs(&self) -> Result<()> {
        for row in self.entries.iter().filter(|row| self.includes(&row.id)) {
            work::check()?;
            let (entry, dir) = self.project.entry(&row.id).ok_or_else(stale)?;
            let shas = entry
                .files
                .iter()
                .map(|file| {
                    let bytes = read(self.project.root(), &format!("{dir}/{file}"))?;
                    Ok((file.as_str(), sha256_hex(&bytes)))
                })
                .collect::<Result<Vec<_>>>()?;
            let files = shas
                .iter()
                .map(|(f, sha)| (*f, sha.as_str()))
                .collect::<Vec<_>>();
            let patch = self
                .project
                .existing_patch(dir, entry)
                .map(|file| read(self.project.root(), &file).map(|data| sha256_hex(&data)))
                .transpose()?;
            let inputs = cache::digest(&files, patch.as_deref());
            if row.status.inputs.as_ref() != Some(&inputs) {
                return Err(stale());
            }
        }
        Ok(())
    }
}
