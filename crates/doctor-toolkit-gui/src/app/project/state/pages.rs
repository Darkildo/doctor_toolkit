//! An incomplete project is only a navigation aid. Keep the report from
//! the last complete scan while refreshing and build bounded previews only
//! when the panel would otherwise show an empty tree.
use super::*;
use doctor_toolkit::project::{SHARED_DIR, SOURCE_DIR};
use std::sync::mpsc::Sender;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(in crate::app::project) struct Identity {
    root: PathBuf,
    id: String,
    snapshot: String,
}

impl Identity {
    pub(in crate::app::project) fn of(project: &Project) -> Self {
        Self {
            root: std::fs::canonicalize(project.root())
                .unwrap_or_else(|_| project.root().to_owned()),
            id: project.config.project.id.clone(),
            snapshot: project.config.game.database_sha256.clone(),
        }
    }
}

type Expanded = HashMap<(String, Option<String>), bool>;

/// Keep only the explicit expand/collapse choices, never the manifests,
/// selection or background tasks of another project.
#[derive(Default)]
pub(in crate::app::project) struct BranchHistory(Vec<(Identity, Expanded)>);

impl BranchHistory {
    pub(in crate::app::project) fn leave(
        &mut self,
        project: Option<Identity>,
        state: &mut ProjectState,
    ) {
        if let Some(identity) = project
            && !state.open.is_empty()
        {
            self.0
                .insert(0, (identity, std::mem::take(&mut state.open)));
            self.0.truncate(8);
        }
    }

    pub(in crate::app::project) fn enter(&mut self, identity: &Identity) -> ProjectState {
        let mut state = ProjectState::default();
        if let Some(i) = self.0.iter().position(|(key, _)| key == identity) {
            state.open = self.0.remove(i).1;
        }
        state
    }
}

pub(super) struct Pages {
    pub identity: Identity,
    pub outline: Arc<Project>,
    pub priority: Vec<String>,
    pub tx: Sender<Arc<Known>>,
    pub wake: egui::Context,
    pub show: bool,
}

impl Pages {
    pub(super) fn read(&self, root: &Path) -> Result<Arc<Project>, String> {
        // Limit the temporary snapshots, including while a hidden tab
        // does not poll its receiver. No prefix is ever cached as complete.
        let mut milestones = [1, 2048, 8192].into_iter().peekable();
        let mut count = 0;
        let project = Project::open_prioritized(root, &self.priority, |prefix| {
            doctor_toolkit::work::check()?;
            if !self.show || milestones.peek().is_none() {
                return Ok(());
            }
            count += prefix.folders.last().unwrap().manifest.resources.len();
            if milestones.peek().is_some_and(|&n| count >= n) {
                while milestones.peek().is_some_and(|&n| count >= n) {
                    milestones.next();
                }
                if Identity::of(prefix) == self.identity {
                    let page = Arc::new(Known::preview(&self.outline, prefix));
                    if self.tx.send(page).is_err() {
                        return Err(doctor_toolkit::Error::Cancelled);
                    }
                    self.wake.request_repaint();
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
        if Identity::of(&project) != self.identity {
            return Err(tr("tree.changed").into());
        }
        Ok(Arc::new(project))
    }
}

impl Known {
    /// Names, types and placements come directly from validated manifests.
    /// No state marker or operation depending on a completed build report
    /// is shown until StatusWatch has checked all the inputs.
    fn preview(outline: &Project, prefix: &Project) -> Self {
        let mut project = outline.clone();
        let mut left = 8192;
        for folder in &prefix.folders {
            if left == 0 {
                break;
            }
            let n = left.min(folder.manifest.resources.len());
            if n == 0 {
                continue;
            }
            let mut manifest =
                doctor_toolkit::project::SourceManifest::new(folder.manifest.stream.clone());
            manifest
                .resources
                .extend_from_slice(&folder.manifest.resources[..n]);
            project.folders.push(doctor_toolkit::project::Folder {
                dir: folder.dir.clone(),
                manifest,
            });
            left -= n;
        }
        project.folders.sort_by(|a, b| a.dir.cmp(&b.dir));
        let entries = project
            .entries()
            .map(|(id, entry, dir)| EntryStatus {
                id,
                dir: dir.to_owned(),
                kind: entry.kind,
                name: entry.name.clone(),
                type_tag: entry.type_tag.clone(),
                state: EntryState::Unchanged,
                patch: None,
                inputs: None,
                workspace_edited: false,
            })
            .collect();
        let mut page = Self::of(
            Arc::new(project),
            ProjectStatus {
                entries,
                ..Default::default()
            },
        );
        page.counts.clear();
        page.has_raw = false;
        page.partial = true;
        page
    }
}

impl BrowserApp {
    pub(super) fn project_priority(&self) -> Vec<String> {
        let mut preferred = Vec::new();
        let stream = |key: &ResourceKey| format!("{SOURCE_DIR}/{}.str", key.stream);
        if let Some(Pending {
            entry: Some(id), ..
        }) = &self.project.state.pending
        {
            // Recover a shared placement or a nonstandard source folder by
            // the selected manifest path, never by opening an arbitrary path.
            if let Some((dir, _)) = id.split_once(".str/") {
                preferred.push(format!("{dir}.str"));
            } else if id.starts_with("shared/") {
                preferred.push(SHARED_DIR.to_owned());
            }
        }
        if let Some(Pending { key, .. }) = &self.project.state.pending {
            preferred.push(stream(key));
        }
        if self.project_elsewhere().is_none() {
            // Pane IDs increase as documents open. Use the most recently
            // opened documents first, independent of hash table order.
            let mut docs: Vec<_> = self
                .docs
                .iter()
                .filter_map(|(&id, doc)| self.live(id).then_some((id, doc.key.as_ref()?)))
                .collect();
            docs.sort_unstable_by_key(|(id, _)| std::cmp::Reverse(*id));
            preferred.extend(docs.iter().map(|(_, key)| stream(key)));
            if !docs.is_empty() {
                preferred.push(SHARED_DIR.to_owned());
            }
        }
        let mut opened = self
            .project
            .state
            .open
            .iter()
            .filter(|((_, kind), open)| kind.is_none() && **open)
            .map(|((dir, _), _)| dir.clone())
            .collect::<Vec<_>>();
        opened.sort();
        preferred.extend(opened);
        preferred
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{project::bench::add_entries, shell_tests::fixture};
    #[test]
    fn reopening_a_project_recovers_its_branches_only_for_the_same_snapshot() {
        let mut f = fixture("tree-identity");
        let project = f.base.join("project");
        f.app.new_document(&project, false, &f.ctx).unwrap();
        let key = ("src/gf2/level.str".into(), None);
        f.app.project.state.open.insert(key.clone(), true);
        f.app.project_forget(&project);
        let original = Project::open_outline(&project).unwrap();
        let mut other = original.clone();
        other.config.game.database_sha256 = "b".repeat(64);
        f.app.project.set(Arc::new(other));
        assert!(f.app.project.state.open.is_empty());
        f.app.project.state.open.insert(key.clone(), false);
        f.app.project.set(Arc::new(original));
        assert_eq!(f.app.project.state.open.get(&key), Some(&true));
        assert_eq!(f.app.project_priority(), vec![key.0]);
    }

    #[test]
    fn expanded_folder_is_actionable_before_full_index_and_keeps_its_anchor() {
        let mut f = fixture("first-page");
        let root = f.base.join("project");
        f.app.new_document(&root, false, &f.ctx).unwrap();
        add_entries(&root, 401);
        let last = "src/gf2/bench/00002.str";
        f.app
            .project
            .state
            .open
            .insert((last.to_owned(), None), true);
        let mut preferred = f.app.project_priority();
        assert_eq!(preferred.first().unwrap(), last);
        preferred.insert(0, "../../unrelated".to_owned());
        let (tx, rx) = channel();
        let outline = Arc::new(Project::open_outline(&root).unwrap());
        let pages = Pages {
            identity: Identity::of(&outline),
            outline: outline.clone(),
            priority: preferred,
            tx,
            wake: f.ctx.clone(),
            show: true,
        };
        let full = pages.read(&root).unwrap();
        let page = rx.try_recv().unwrap();
        assert!(page.partial && page.counts.is_empty());
        assert_eq!(page.status.entries.len(), 1);
        let id = &page.status.entries[0].id;
        assert!(id.starts_with(last));
        let key = page.details(id).unwrap().1.keys[0].clone();
        assert_eq!(full.folders, Project::open(&root).unwrap().folders);
        let all = Known::preview(&outline, &full);
        let docs = Documents::default();
        let mut visible = Rows {
            of: Some((page.clone(), "bin".into(), Scope::All)),
            rows: rows(&page, "bin", Scope::All, &docs, &HashMap::new()),
            ..Default::default()
        };
        let updated = rows(&all, "bin", Scope::All, &docs, &HashMap::new());
        for i in 0..3 {
            visible.offset = i as f32 * 23. + 2.5;
            let y = visible.restore_offset(&all, &updated, 23.).unwrap();
            assert_eq!(y, (updated.len() - 3 + i) as f32 * 23. + 2.5);
        }

        f.app.project.state.known = Some(page.clone());
        f.app.project.filter = "keep me".into();
        f.app.project_restore_placement(key.clone(), id.clone());
        assert_eq!(f.app.project_placement(), Some((key.clone(), id.clone())));
        f.app.project_pending(&page);
        assert_eq!(f.app.project.selected.as_ref(), Some(id));
        assert_eq!(f.app.project.filter, "keep me");
        let wrong = all.status.entries[0].id.clone();
        let mut checked = all;
        checked.partial = false;
        f.app.project.selected = None;
        f.app.project_restore_placement(key, wrong);
        f.app.project_pending(&checked);
        assert!(f.app.project.selected.is_none());
        assert!(f.app.project_placement().is_none());
    }
}
