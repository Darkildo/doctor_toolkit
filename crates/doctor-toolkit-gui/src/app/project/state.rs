//! What the Project panel shows, worked out beside the window: the state of
//! every entry ([`StatusWatch`]) and the list of them. The window draws the
//! rows that are on the screen and nothing else, so a project of a hundred
//! thousand entries costs a frame as much as one of ten.

mod anchor;
mod pages;
use pages::Pages;
pub(super) use pages::{BranchHistory, Identity};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use doctor_toolkit::project::{
    Entry, EntryState, EntryStatus, Project, ProjectStatus, StatusWatch,
};
use doctor_toolkit::work::Work;
use doctor_toolkit::workspace::{ResourceKey, Workspace};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::{state_color, state_text};
use crate::app::{BrowserApp, Level};

/// The files are checked for changes this often while the panel is shown;
/// less often when that takes long.
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// The state of a project with what the panel asks of it in every frame.
pub(super) struct Known {
    pub project: Arc<Project>,
    pub status: ProjectStatus,
    /// A navigation preview. Source status is not available until the final scan.
    pub partial: bool,
    /// Entries by state, in the order of the panel's line of counts.
    pub counts: Vec<(EntryState, usize)>,
    pub to_build: usize,
    /// It has raw entries that can be documents.
    pub has_raw: bool,
    folders: Vec<FolderRows>,
    /// The entries, by folder, then type; indices into `status.entries`.
    order: Vec<u32>,
    /// What the filter looks at, in lower case, by entry.
    words: Vec<String>,
    /// Both directions are indexed off the UI thread, including all
    /// placements of an entry shared between streams.
    by_key: HashMap<ResourceKey, usize>,
    by_path: HashMap<String, (usize, usize, usize)>,
}

struct FolderRows {
    /// In `order`.
    entries: Range<usize>,
    /// Runs of one type in `order`.
    types: Vec<Range<usize>>,
}

impl Known {
    fn of(project: Arc<Project>, status: ProjectStatus) -> Self {
        let entries = &status.entries;
        let mut order: Vec<u32> = (0..entries.len() as u32).collect();
        let at = |i: u32| &entries[i as usize];
        // The entries of a folder follow each other.
        let mut folders = Vec::new();
        let mut start = 0;
        while start < order.len() {
            let dir = &at(order[start]).dir;
            let len = order[start..]
                .iter()
                .take_while(|&&i| at(i).dir == *dir)
                .count();
            let run = &mut order[start..start + len];
            run.sort_by(|&a, &b| at(a).type_tag.cmp(&at(b).type_tag));
            let mut types: Vec<Range<usize>> = Vec::new();
            for i in start..start + len {
                match types.last_mut() {
                    Some(t) if at(order[t.start]).type_tag == at(order[i]).type_tag => {
                        t.end = i + 1;
                    }
                    _ => types.push(i..i + 1),
                }
            }
            folders.push(FolderRows {
                entries: start..start + len,
                types,
            });
            start += len;
        }
        let mut words: Vec<String> = entries
            .iter()
            .map(|e| format!("{}\n{}\n{}", e.id, e.name, e.type_tag).to_lowercase())
            .collect();
        let mut by_key = HashMap::new();
        let mut by_path = HashMap::with_capacity(entries.len());
        // Resolve paths explicitly so changes in status order cannot
        // misdirect edits to another entry.
        for (f, folder) in project.folders.iter().enumerate() {
            for (e, entry) in folder.manifest.resources.iter().enumerate() {
                by_path.insert(
                    format!("{}/{}", folder.dir, entry.files[0]),
                    (f, e, usize::MAX),
                );
            }
        }
        for (at, status) in entries.iter().enumerate() {
            if let Some((f, e, row)) = by_path.get_mut(&status.id) {
                *row = at;
                for key in &project.folders[*f].manifest.resources[*e].keys {
                    words[at].push('\n');
                    words[at].push_str(&key.to_string().to_lowercase());
                    by_key.entry(key.clone()).or_insert(at);
                }
            }
        }
        let counts = [
            EntryState::Unchanged,
            EntryState::Modified,
            EntryState::Built,
            EntryState::OutOfSync,
            EntryState::Conflict,
            EntryState::Removed,
            EntryState::Missing(String::new()),
            EntryState::ViewChanged,
        ];
        Self {
            partial: false,
            counts: counts.map(|s| (s.clone(), status.count(&s))).to_vec(),
            to_build: status.to_build(),
            has_raw: super::convert::has_raw(&project),
            folders,
            order,
            words,
            by_key,
            by_path,
            project,
            status,
        }
    }

    pub(super) fn details(&self, id: &str) -> Option<(&EntryStatus, &Entry)> {
        let &(f, e, row) = self.by_path.get(id)?;
        let state = self.status.entries.get(row)?;
        (state.id == id).then(|| (state, &self.project.folders[f].manifest.resources[e]))
    }

    fn entry(&self, at: usize) -> &EntryStatus {
        &self.status.entries[self.order[at] as usize]
    }
}

/// What the worker needs again the next time.
#[derive(Default)]
struct Reader {
    project: Option<Arc<Project>>,
    watch: StatusWatch,
    /// The workspace as read for the last look, and what it was then.
    workspace: Option<(Mark, PathBuf, Workspace)>,
}

/// The state of the workspace a status is of.
pub(super) type Mark = (usize, usize, u64);

struct Looked {
    reader: Reader,
    known: Result<Arc<Known>, String>,
}

struct Pending {
    key: ResourceKey,
    entry: Option<String>,
    quiet: bool,
}

struct Look {
    pages: Receiver<Arc<Known>>,
    work: Work,
    rx: Receiver<Looked>,
    root: PathBuf,
    mark: Mark,
    started: Instant,
    /// The panel asked for a newer one since.
    outdated: bool,
}

impl Drop for Look {
    fn drop(&mut self) {
        // The user closed the project during a scan.
        self.work.cancel();
    }
}

/// The state of the project of the panel, and the look at the files that is
/// under way.
#[derive(Default)]
pub(super) struct ProjectState {
    pub known: Option<Arc<Known>>,
    /// When it was worked out, and for which workspace state.
    checked: Option<(Instant, Mark)>,
    /// How long that took.
    took: Duration,
    look: Option<Look>,
    paused: bool,
    reveal: bool,
    /// The project may still be loading when a tab asks to reveal a key.
    pending: Option<Pending>,
    pub(super) placement: Option<ResourceKey>,
    /// The manifests are read again by the next look.
    read_again: bool,
    /// Why the project could not be read the last time.
    pub error: Option<String>,
    reader: Reader,
    /// Folders and types the user opened or closed.
    open: HashMap<(String, Option<String>), bool>,
    /// A collapsed branch in the main tree should not hide open documents.
    outputs_open: HashMap<(String, Option<String>), bool>,
    docs_open: HashMap<(String, Option<String>), bool>,
    rows: Rows,
}

impl ProjectState {
    /// The manifests, the files or the workspace may be others now.
    pub fn read_again(&mut self) {
        self.paused = false;
        self.read_again = true;
        self.checked = None;
        self.discard_partial();
        if let Some(look) = &mut self.look {
            look.outdated = true;
            look.work.cancel();
        }
    }

    fn discard_partial(&mut self) {
        if self.known.as_ref().is_some_and(|p| p.partial) {
            self.known = None;
            self.rows = Rows::default();
        }
    }

    fn stale(&self, mark: Mark) -> bool {
        // A look that takes a second is not taken every two.
        let every = CHECK_EVERY.max(self.took * 10);
        !self.paused
            && self
                .checked
                .is_none_or(|(at, seen)| seen != mark || at.elapsed() >= every)
    }

    pub fn progress(&self, ui: &mut egui::Ui) {
        if let Some(look) = &self.look {
            if self.known.as_ref().is_some_and(|p| !p.partial)
                && look.started.elapsed() < Duration::from_millis(250)
            {
                return;
            }
            ui.horizontal_wrapped(|ui| {
                if look.work.is_cancelled() {
                    ui.spinner();
                    ui.label(tr("ux.project_stopping"));
                    return;
                }
                let progress = look.work.progress();
                ui.label(tr("project.reading"));
                if let Some(page) = self.known.as_ref().filter(|k| k.partial) {
                    ui.weak(trf(
                        "tree.partial",
                        &[("entries", &page.status.entries.len())],
                    ));
                }
                if let Some(value) = progress.fraction() {
                    ui.add(
                        egui::ProgressBar::new(value)
                            .desired_width(140.0)
                            .text(format!("{}/{}", progress.done, progress.total)),
                    );
                } else {
                    ui.spinner();
                }
                if look.work.can_cancel() && ui.small_button(tr("status.cancel")).clicked() {
                    look.work.cancel();
                }
            });
        } else if self.paused {
            ui.label(tr("ux.project_paused"));
        } else if let Some(error) = &self.error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                trf("project.cannot_read", &[("error", error)]),
            );
        }
    }

    pub fn looking(&self) -> bool {
        self.look.is_some()
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Scope {
    #[default]
    All,
    Changed,
    Built,
    Tabs,
    Drafts,
}

/// A source can be shared by multiple streams. Keep the exact key for
/// returning to the right tab, even for an edit parked outside the dock.
#[derive(Default)]
pub(super) struct Documents {
    tabs: HashMap<usize, ResourceKey>,
    drafts: HashMap<usize, ResourceKey>,
}

impl Documents {
    pub(super) fn select(&self, ui: &mut egui::Ui, scope: &mut Scope) {
        // A disabled child UI inherits just the leftover width of this row.
        // Add each button directly so egui can wrap the entire control.
        let mut button = |choice, title: String, enabled: bool| {
            let selected = *scope == choice;
            let response = ui.add_enabled(
                enabled || selected,
                egui::Button::selectable(selected, title).wrap_mode(egui::TextWrapMode::Extend),
            );
            if response.clicked() {
                *scope = choice;
            }
            response
        };
        button(Scope::All, tr("project.all_sources").into(), true);
        button(Scope::Changed, tr("project.only_changed").into(), true);
        button(Scope::Built, tr("project.outputs").into(), true)
            .on_hover_text(tr("project.outputs_hint"));
        for (choice, title, count) in [
            (Scope::Tabs, "project.tab_count", self.tabs.len()),
            (Scope::Drafts, "ux.drafts", self.drafts.len()),
        ] {
            button(choice, trf(title, &[("n", &count)]), count > 0);
        }
    }

    fn target(&self, scope: Scope, row: usize) -> Option<&ResourceKey> {
        if scope == Scope::Tabs {
            self.tabs.get(&row)
        } else {
            self.drafts.get(&row).or_else(|| self.tabs.get(&row))
        }
    }
}

impl BrowserApp {
    pub(super) fn project_documents(&self, known: &Known) -> Documents {
        use crate::app::unsaved::DraftOf;
        // Walk only the open tabs and unsaved views. The lookup already
        // covers all placements, including those outside the first stream.
        let mut out = Documents::default();
        for (&id, doc) in &self.docs {
            if self.live(id)
                && let Some(key) = &doc.key
                && let Some(&row) = known.by_key.get(key)
            {
                out.tabs
                    .entry(row)
                    .and_modify(|previous| {
                        if key < previous {
                            previous.clone_from(key);
                        }
                    })
                    .or_insert_with(|| key.clone());
            }
        }
        for item in self.unsaved_documents() {
            let key = match &item.of {
                DraftOf::Parked(key) => Some(key),
                of => self.draft(of).and_then(|d| d.key.as_ref()),
            };
            if let Some(key) = key
                && let Some(&row) = known.by_key.get(key)
            {
                out.drafts.entry(row).or_insert_with(|| key.clone());
            }
        }
        out
    }
}

/// The rows of the list, made again when what they show changes.
#[derive(Default)]
struct Rows {
    offset: f32,
    of: Option<(Arc<Known>, String, Scope)>,
    docs: Documents,
    rows: Vec<Row>,
}

enum Row {
    Folder {
        at: usize,
        title: String,
        open: bool,
    },
    Type {
        at: usize,
        title: String,
        open: bool,
    },
    Entry(usize),
    Unknown(usize),
}

fn rows(
    known: &Known,
    filter: &str,
    scope: Scope,
    docs: &Documents,
    opened: &HashMap<(String, Option<String>), bool>,
) -> Vec<Row> {
    let unchanged = |at: usize| known.entry(at).state == EntryState::Unchanged;
    let wanted = |at: &usize| {
        let row = known.order[*at] as usize;
        let included = match scope {
            Scope::All => true,
            Scope::Changed => !unchanged(*at),
            Scope::Built => known.entry(*at).state == EntryState::Built,
            Scope::Tabs => docs.tabs.contains_key(&row),
            Scope::Drafts => docs.drafts.contains_key(&row),
        };
        included && (filter.is_empty() || known.words[row].contains(filter))
    };
    let subset = matches!(scope, Scope::Tabs | Scope::Drafts | Scope::Built);
    let mut out = Vec::new();
    for folder in &known.folders {
        let first = folder.entries.start;
        let dir = &known.entry(first).dir;
        let shown = folder.entries.clone().filter(wanted).count();
        if shown == 0 {
            continue;
        }
        let changed = (folder.entries.clone().filter(wanted))
            .filter(|&at| !unchanged(at))
            .count();
        let title = match changed {
            0 => format!("{dir} ({shown})"),
            _ => format!("{dir} ({shown} / {changed})"),
        };
        let open = (opened.get(&(dir.clone(), None)).copied())
            .unwrap_or(subset || !filter.is_empty() || changed > 0);
        out.push(Row::Folder {
            at: first,
            title,
            open,
        });
        if !open {
            continue;
        }
        for of_type in &folder.types {
            let entries: Vec<usize> = of_type.clone().filter(wanted).collect();
            if entries.is_empty() {
                continue;
            }
            let tag = &known.entry(of_type.start).type_tag;
            let open = (opened.get(&(dir.clone(), Some(tag.clone()))).copied()).unwrap_or(
                subset || !filter.is_empty() || entries.iter().any(|&at| !unchanged(at)),
            );
            out.push(Row::Type {
                at: of_type.start,
                title: format!("{tag} ({})", entries.len()),
                open,
            });
            if open {
                out.extend(entries.into_iter().map(Row::Entry));
            }
        }
    }
    if !subset {
        out.extend((0..known.status.unknown_files.len()).map(Row::Unknown));
    }
    out
}

impl BrowserApp {
    /// The workspace state the status depends on.
    fn project_ws_mark(&self) -> Mark {
        let (head, last) = self.history_place();
        let len = self.workspace.as_ref().map_or(0, Workspace::len);
        (head, len, last)
    }

    /// Takes the state that was worked out, and looks again when it is time.
    /// Call every frame the panel is shown.
    pub(super) fn project_look(&mut self, ctx: &egui::Context) {
        self.project_looked();
        // A task changes the files or the workspace: after it.
        let task = self.job.as_ref().is_some_and(|job| job.is_task);
        if !task
            && !self.project.state.looking()
            && self.project.state.stale(self.project_ws_mark())
        {
            self.project_refresh(ctx);
        }
        let wait = match self.project.state.looking() {
            true => Duration::from_millis(100),
            false => CHECK_EVERY,
        };
        ctx.request_repaint_after(wait);
    }

    /// Looks at the files of the project on a worker thread.
    pub(super) fn project_refresh(&mut self, ctx: &egui::Context) {
        let Some(root) = self.project.dir() else {
            return;
        };
        if self.project.state.looking() {
            return;
        }
        let mark = self.project_ws_mark();
        // The workspace is on the disk as it is here; one that is not saved
        // yet is empty.
        let (saved, own) = match &self.workspace {
            Some(ws) if ws.is_saved() => (Some(ws.dir().to_owned()), None),
            Some(ws) => (None, Some(ws.reader())),
            None => match self.workspace_for_reading() {
                Ok(ws) => (None, Some(ws)),
                Err(_) => return,
            },
        };
        let (send, pages) = channel();
        let progress = Pages {
            priority: self.project_priority(),
            outline: self.project.project.as_ref().unwrap().clone(),
            identity: self.project.identity.clone().unwrap(),
            tx: send,
            wake: ctx.clone(),
            show: self
                .project
                .state
                .known
                .as_ref()
                .is_none_or(|k| k.status.entries.is_empty()),
        };
        let state = &mut self.project.state;
        let mut reader = std::mem::take(&mut state.reader);
        if std::mem::take(&mut state.read_again) {
            reader.project = None;
        }
        let (tx, rx) = channel();
        let wake = ctx.clone();
        let dir = root.clone();
        let work = Work::new();
        let task = work.clone();
        let previous = state.known.clone();
        std::thread::spawn(move || {
            let known = task.run(|| reader.look(&dir, mark, saved, own, previous, progress));
            let _ = tx.send(Looked { reader, known });
            wake.request_repaint();
        });
        self.project.state.look = Some(Look {
            pages,
            work,
            rx,
            root,
            mark,
            started: Instant::now(),
            outdated: false,
        });
        // Tests see the state at once, as they see the end of a task.
        #[cfg(test)]
        if !self.tasks.in_background {
            while self.project.state.looking() {
                self.project_looked();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn project_looked(&mut self) {
        let current = self.project_ws_mark();
        let state = &mut self.project.state;
        let Some(look) = &state.look else { return };
        let looked = match look.rx.try_recv() {
            Ok(looked) => looked,
            Err(TryRecvError::Empty) => {
                if !look.outdated && current == look.mark && !look.work.is_cancelled() {
                    if let Some(page) = look.pages.try_iter().last() {
                        state.known = Some(page);
                        state.error = None;
                    }
                } else {
                    state.discard_partial();
                }
                return;
            }
            // It panicked; the log has it. Not again at once.
            Err(TryRecvError::Disconnected) => {
                state.checked = Some((Instant::now(), look.mark));
                state.look = None;
                state.discard_partial();
                return;
            }
        };
        let look = state.look.take().expect("checked above");
        // The reader cache and results both belong to this project.
        if self.project.dir().as_deref() != Some(look.root.as_path()) {
            return;
        }
        let state = &mut self.project.state;
        state.reader = looked.reader;
        if look.outdated || current != look.mark {
            state.discard_partial();
            state.checked = None;
            return;
        }
        if look.work.is_cancelled() {
            // A periodic refresh must not restart a scan just cancelled.
            state.discard_partial();
            state.paused = true;
            return;
        }
        state.took = look.started.elapsed();
        state.checked = Some((Instant::now(), look.mark));
        match looked.known {
            Ok(known) => {
                state.known = Some(known);
                state.error = None;
            }
            // A task wrote what was being read: it is read again after it.
            Err(_) if self.job.as_ref().is_some_and(|j| j.is_task) => {
                self.project.state.read_again();
            }
            Err(error) => {
                state.discard_partial();
                // Keep the previous selection and rows available after an error.
                // Said once, however often it is tried.
                if state.error.as_ref() != Some(&error) {
                    state.error = Some(error.clone());
                    self.notify(
                        Level::Error,
                        trf("project.cannot_read", &[("error", &error)]),
                    );
                }
            }
        }
    }

    /// Move to the next item with this status, including a missing file
    /// whose name is carried by the state.
    pub(super) fn project_next(&mut self, known: &Known, wanted: &EntryState) {
        let entries = &known.status.entries;
        let next = entries
            .iter()
            .position(|e| Some(&e.id) == self.project.selected.as_ref())
            .map_or(0, |i| i + 1);
        let same =
            |e: &&EntryStatus| std::mem::discriminant(&e.state) == std::mem::discriminant(wanted);
        let Some(entry) = entries[next..].iter().chain(&entries[..next]).find(same) else {
            return;
        };
        self.project_reveal_entry(&entry.id);
    }

    pub(in crate::app) fn project_reveal_key(&mut self, key: ResourceKey) {
        self.project_reveal_placement(key, None);
    }

    pub(in crate::app) fn project_reveal_placement(
        &mut self,
        key: ResourceKey,
        entry: Option<String>,
    ) {
        if self.project_refused() || self.project.project.is_none() {
            return;
        }
        if let Some(id) = entry {
            self.project_restore_placement(key, id);
            if let Some(pending) = &mut self.project.state.pending {
                pending.quiet = false;
            }
        } else {
            self.project.state.pending = Some(Pending {
                key,
                entry: None,
                quiet: false,
            });
        }
        self.open_project_tab();
    }

    /// Keep a restored tab's focus and the user's current search. A
    /// requested source must still contain the exact same placement.
    pub(in crate::app) fn project_restore_placement(&mut self, key: ResourceKey, entry: String) {
        if self.project.project.is_none() || self.project_elsewhere().is_some() {
            return;
        }
        let state = &mut self.project.state;
        state.pending = Some(Pending {
            key,
            entry: Some(entry),
            quiet: true,
        });
        if state.looking() && state.known.as_ref().is_none_or(|k| k.partial) {
            state.read_again();
        }
    }

    pub(in crate::app) fn project_placement(&self) -> Option<(ResourceKey, String)> {
        if self.project_elsewhere().is_some() {
            return None;
        }
        let state = &self.project.state;
        if let Some(Pending {
            key,
            entry: Some(id),
            ..
        }) = &state.pending
        {
            if let Some(known) = state.known.as_ref().filter(|k| !k.partial)
                && known
                    .details(id)
                    .is_none_or(|(_, entry)| !entry.keys.contains(key))
            {
                return None;
            }
            return Some((key.clone(), id.clone()));
        }
        let id = self.project.selected.as_ref()?;
        let (_, entry) = state.known.as_ref()?.details(id)?;
        let key = match &state.placement {
            Some(key) if !entry.keys.contains(key) => return None,
            Some(key) => key,
            None => entry.keys.first()?,
        };
        Some((key.clone(), id.clone()))
    }

    pub(super) fn project_pending(&mut self, known: &Known) {
        let Some(pending) = self.project.state.pending.as_ref() else {
            return;
        };
        let key = &pending.key;
        let id = match &pending.entry {
            Some(id) => known
                .details(id)
                .filter(|(_, entry)| entry.keys.contains(key))
                .map(|(entry, _)| entry.id.as_str()),
            None => known
                .by_key
                .get(key)
                .map(|&row| known.status.entries[row].id.as_str()),
        };
        if id.is_none() && known.partial {
            return;
        }
        let pending = self.project.state.pending.take().unwrap();
        if let Some(id) = id {
            if pending.quiet {
                self.project.selected = Some(id.to_owned());
                self.project.state.reveal =
                    self.project.filter.is_empty() && self.project.scope == Scope::All;
            } else {
                self.project_reveal_entry(id);
            }
            self.project.state.placement = Some(pending.key);
        } else if !pending.quiet {
            self.notify(
                Level::Warning,
                trf("project.no_source", &[("key", &pending.key)]),
            );
        }
    }

    pub(in crate::app) fn project_reveal_entry(&mut self, id: &str) {
        self.project.state.pending = None;
        self.project.state.placement = None;
        self.project.selected = Some(id.to_owned());
        self.project.filter.clear();
        self.project.scope = Scope::All;
        self.project.state.reveal = true;
    }

    fn expand_selected(&mut self, known: &Known) {
        let Some((entry, _)) = self
            .project
            .selected
            .as_deref()
            .and_then(|id| known.details(id))
        else {
            return;
        };
        let state = &mut self.project.state;
        state.open.insert((entry.dir.clone(), None), true);
        state
            .open
            .insert((entry.dir.clone(), Some(entry.type_tag.clone())), true);
        state.rows.of = None;
    }

    /// The folders, the types and the entries of the project. Returns the
    /// entry that was clicked.
    pub(super) fn project_rows(
        &mut self,
        ui: &mut egui::Ui,
        known: &Arc<Known>,
        docs: Documents,
    ) -> Option<String> {
        if self.project.state.reveal {
            self.expand_selected(known);
        }
        let filter = self.project.filter.to_lowercase();
        let scope = self.project.scope;
        let state = &mut self.project.state;
        let same = state.rows.of.as_ref().is_some_and(|(of, words, only)| {
            Arc::ptr_eq(of, known)
                && *words == filter
                && *only == scope
                && match scope {
                    Scope::Tabs => state.rows.docs.tabs == docs.tabs,
                    Scope::Drafts => state.rows.docs.drafts == docs.drafts,
                    _ => true,
                }
        });
        let opened = match scope {
            Scope::Drafts | Scope::Tabs => &mut state.docs_open,
            Scope::Built => &mut state.outputs_open,
            _ => &mut state.open,
        };
        let height = ui.spacing().interact_size.y;
        let stride = height + ui.spacing().item_spacing.y;
        let mut restore = None;
        if !same {
            let items = rows(known, &filter, scope, &docs, opened);
            if state.rows.of.as_ref().is_some_and(|(of, words, only)| {
                !Arc::ptr_eq(of, known) && *words == filter && *only == scope
            }) {
                restore = state.rows.restore_offset(known, &items, stride);
            }
            state.rows.rows = items;
            state.rows.of = Some((known.clone(), filter, scope));
        }
        state.rows.docs = docs;
        let docs = &state.rows.docs;
        let mut clicked = None;
        let mut open_tab = None;
        let mut turned = None;
        let selected = self.project.selected.as_deref();
        let list = &state.rows.rows;
        let mut area =
            egui::ScrollArea::vertical().id_salt(("project_tree", &self.project.identity));
        if std::mem::take(&mut state.reveal)
            && let Some(i) = list.iter().position(
                |r| matches!(r,Row::Entry(at) if Some(known.entry(*at).id.as_str())==selected),
            )
        {
            area = area.vertical_scroll_offset(i.saturating_sub(1) as f32 * stride);
        } else if let Some(top) = restore {
            area = area.vertical_scroll_offset(top);
        }
        let output =
            area.auto_shrink([false, false])
                .show_rows(ui, height, list.len(), |ui, range| {
                    for row in &list[range] {
                        ui.horizontal(|ui| {
                            ui.set_height(height);
                            let (indent, title, open) = match row {
                                Row::Folder { title, open, .. } => (0.0, title, *open),
                                Row::Type { title, open, .. } => (1.0, title, *open),
                                Row::Entry(at) => {
                                    let e = known.entry(*at);
                                    ui.add_space(3.0 * ui.spacing().indent);
                                    if known.partial {
                                        ui.weak("…").on_hover_text(tr("project.reading"));
                                    } else {
                                        ui.label(RichText::new("●").color(
                                            crate::app::theme::status_color(
                                                ui,
                                                state_color(&e.state),
                                            ),
                                        ))
                                        .on_hover_text(state_text(&e.state));
                                    }
                                    let file = e.id.rsplit('/').next().unwrap_or(&e.id);
                                    let row = known.order[*at] as usize;
                                    let title = if docs.drafts.contains_key(&row) {
                                        format!("* {file}")
                                    } else if docs.tabs.contains_key(&row) {
                                        format!("▸ {file}")
                                    } else {
                                        file.to_owned()
                                    };
                                    let chosen = selected == Some(e.id.as_str());
                                    let item = ui
                                        .add(egui::Button::selectable(chosen, title).truncate())
                                        .on_hover_text(format!(
                                            "{}\n{}",
                                            e.id,
                                            tr("project.tab_hint")
                                        ));
                                    if item.clicked() {
                                        clicked = Some(e.id.clone());
                                        if item.double_clicked() {
                                            open_tab = docs
                                                .target(scope, row)
                                                .or_else(|| {
                                                    known.details(&e.id).and_then(|(_, entry)| {
                                                        state
                                                            .placement
                                                            .as_ref()
                                                            .filter(|key| {
                                                                chosen && entry.keys.contains(key)
                                                            })
                                                            .or_else(|| entry.keys.first())
                                                    })
                                                })
                                                .cloned();
                                        }
                                    }
                                    return;
                                }
                                Row::Unknown(i) => {
                                    let path = &known.status.unknown_files[*i];
                                    let text = trf("project.unknown_file", &[("path", path)]);
                                    ui.label(RichText::new(text).weak());
                                    return;
                                }
                            };
                            ui.add_space(indent * ui.spacing().indent);
                            let sign = if open { "▼" } else { "▶" };
                            let text = format!("{sign} {title}");
                            if ui.selectable_label(false, text).clicked() {
                                turned = Some((row, !open));
                            }
                        });
                    }
                });
        state.rows.offset = output.state.clamped_offset().y;
        if let Some((row, open)) = turned {
            let key = match row {
                Row::Folder { at, .. } => (known.entry(*at).dir.clone(), None),
                Row::Type { at, .. } => {
                    let e = known.entry(*at);
                    (e.dir.clone(), Some(e.type_tag.clone()))
                }
                Row::Entry(_) | Row::Unknown(_) => return clicked,
            };
            opened.insert(key, open);
            state.rows.of = None;
        }
        if clicked.is_some() {
            state.pending = None;
            if open_tab.is_some() || clicked.as_deref() != selected {
                state.placement = open_tab.clone();
            }
        }
        if let Some(key) = open_tab {
            self.project_open_tab(&key);
        }
        clicked
    }

    pub(super) fn project_open_tab(&mut self, key: &ResourceKey) {
        if self.project_refused() || self.project.project.is_none() {
            return;
        }
        self.open_workspace_tab(key);
    }
}

impl Reader {
    fn look(
        &mut self,
        root: &Path,
        mark: Mark,
        saved: Option<PathBuf>,
        own: Option<Workspace>,
        previous: Option<Arc<Known>>,
        pages: Pages,
    ) -> Result<Arc<Known>, String> {
        let text = |e: doctor_toolkit::Error| e.to_string();
        let project = match &self.project {
            Some(project) => project.clone(),
            None => pages.read(root)?,
        };
        self.project = Some(project.clone());
        let status = match (saved, own) {
            (_, Some(ws)) => self.watch.status(&project, &ws),
            (Some(dir), None) => {
                let same = (self.workspace.take())
                    .filter(|(at, of, _)| *at == mark && *of == dir)
                    .map(|(_, _, ws)| ws);
                let ws = match same {
                    Some(ws) => ws,
                    None => Workspace::open_read_only(&dir).map_err(text)?,
                };
                let status = self.watch.status(&project, &ws);
                self.workspace = Some((mark, dir, ws));
                status
            }
            (None, None) => unreachable!("one of them is given"),
        };
        let status = status.map_err(text)?;
        // Compare on the worker. If the manifest and all entries are
        // unchanged, avoid freeing a large result and rebuilding the
        // filtered rows on the UI thread after each periodic scan.
        if let Some(known) = previous
            && Arc::ptr_eq(&known.project, &project)
            && known.status == status
        {
            return Ok(known);
        }
        Ok(Arc::new(Known::of(project, status)))
    }
}

#[cfg(test)]
mod tests {
    use doctor_toolkit::testing as mini;

    use super::*;
    use crate::app::shell_tests::{Fixture, fixture, seen};

    #[test]
    fn narrow_source_filters_wrap_whole_buttons_even_when_disabled() {
        let ctx = egui::Context::default();
        for width in [245., 310., 380., 425., 460., 510.] {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_width(width);
                ui.horizontal_wrapped(|ui| {
                    let mut scope = Scope::All;
                    Documents::default().select(ui, &mut scope);
                });
            });
            output.textures_delta.clear();
            for key in ["project.tab_count", "ux.drafts"] {
                let text = trf(key, &[("n", &0)]);
                let rects = seen(&output, &text);
                assert_eq!(rects.len(), 1, "{text} at {width}");
                assert!(
                    rects[0].height() < 24. && rects[0].right() <= width + 2.,
                    "{text} at {width}: {rects:?}"
                );
            }
        }
    }

    fn panel(f: &mut Fixture) -> egui::FullOutput {
        let ctx = f.ctx.clone();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| f.app.project_pane(ui));
        output.textures_delta.clear();
        output
    }

    fn until_known(f: &mut Fixture) -> Arc<Known> {
        let started = Instant::now();
        loop {
            panel(f);
            if let (Some(known), false) = (
                f.app.project.state.known.clone(),
                f.app.project.state.looking(),
            ) {
                return known;
            }
            assert!(started.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn built_results_follow_the_project_status_and_match_placement_keys() {
        let mut f = fixture("project-results");
        f.app.project.new_streams = mini::LEVEL.to_owned();
        f.app.project_new(f.base.join("Mod"));
        let known = until_known(&mut f);
        let mut status = known.status.clone();
        let (key, &row) = known.by_key.iter().next().unwrap();
        status.entries[row].state = EntryState::Built;
        status.unknown_files.push("unrelated.json".into());
        let shown = |known: &Known, query: &str| {
            rows(
                known,
                query,
                Scope::Built,
                &Documents::default(),
                &HashMap::new(),
            )
            .into_iter()
            .filter_map(|r| match r {
                Row::Entry(i) => Some(known.order[i] as usize),
                Row::Unknown(..) => panic!("a non-source file cannot be built"),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        let result = Known::of(known.project.clone(), status.clone());
        assert_eq!(shown(&result, &key.to_string().to_lowercase()), [row]);
        assert!(shown(&result, "missing-output").is_empty());
        status.entries[row].state = EntryState::OutOfSync;
        let stale = Known::of(known.project.clone(), status);
        assert!(shown(&stale, "").is_empty());
    }

    #[test]
    fn tab_navigation_reveals_nested_entries_and_preserves_a_draft() {
        use crate::app::asset_tab::AssetCmd;

        let mut f = fixture("project-tab-navigation");
        let game = f.app.base_game().unwrap();
        let db = doctor_toolkit::asset_db::Database::build(&game, &f.base.join("db")).unwrap();
        let source = doctor_toolkit::game::GameInstance::from_database(db);
        f.app
            .create_logic_project(Arc::new(source), f.base.join("Logic"));
        f.wait();
        let known = until_known(&mut f);
        let id = f.type_in_tab("Draft");
        let key = f.app.key_of(f.strings()).unwrap();
        let target = &known.status.entries[known.by_key[&key]];
        let (status, entry) = known.details(&target.id).unwrap();
        assert_eq!(status.id, target.id);
        assert!(entry.keys.contains(&key));

        // A collapsed group and a restrictive filter must not hide a reveal.
        f.app.project.filter = "no such entry".into();
        f.app.project.scope = Scope::Changed;
        f.app
            .project
            .state
            .open
            .insert((target.dir.clone(), None), false);
        f.app
            .asset_cmd(f.strings(), AssetCmd::ShowInProject, &f.ctx);
        panel(&mut f);
        assert_eq!(f.app.project.selected.as_ref(), Some(&target.id));
        assert!(
            f.app
                .project
                .state
                .rows
                .rows
                .iter()
                .any(|r| { matches!(r, Row::Entry(i) if known.entry(*i).id == target.id) })
        );
        let other = known
            .by_key
            .keys()
            .find(|k| known.by_key[*k] != known.by_key[&key])
            .unwrap();
        f.app.project_open_tab(other);
        f.app.apply_dock_ops();
        assert_eq!(f.app.docs.len(), 2);
        f.app.project_open_tab(&key);
        f.app.apply_dock_ops();
        assert_eq!(f.app.docs.len(), 2);
        assert!(f.unsaved(id));
        assert!(f.labels().is_empty());

        let rows_of = |f: &mut Fixture, scope| {
            f.app.project.scope = scope;
            panel(f);
            f.app
                .project
                .state
                .rows
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::Entry(i) => Some(known.entry(*i).id.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        f.app
            .project
            .state
            .open
            .insert((target.dir.clone(), None), false);
        assert_eq!(rows_of(&mut f, Scope::Tabs).len(), 2);
        assert_eq!(
            rows_of(&mut f, Scope::Drafts),
            std::slice::from_ref(&target.id)
        );
        let docs = f.app.project_documents(&known);
        assert_eq!(docs.target(Scope::Drafts, known.by_key[&key]), Some(&key));
        assert!(f.app.save_documents().is_empty());
        assert!(rows_of(&mut f, Scope::Drafts).is_empty());
        assert_eq!(rows_of(&mut f, Scope::Tabs).len(), 2);

        // The freshly saved group also links to the source by key.
        let head = f.app.workspace.as_ref().unwrap().head();
        f.app.project.selected = None;
        crate::app::history::tests::click(&mut f, egui::vec2(980., 220.), tr("history.source"));
        panel(&mut f);
        assert_eq!(f.app.project.selected.as_ref(), Some(&target.id));
        assert_eq!(f.app.workspace.as_ref().unwrap().head(), head);
    }

    /// The panel is drawn while the project is read, follows an edit without
    /// being told, and shows nothing of another project that is opened.
    #[test]
    fn the_state_comes_from_beside_the_window() {
        let mut f = fixture("project-state");
        let ctx = f.ctx.clone();
        let (root, other) = (f.base.join("Mod"), f.base.join("Other"));
        f.app.new_document(&other, false, &ctx).unwrap();
        f.app.new_document(&root, false, &ctx).unwrap();
        f.record_text(f.strings(), 1, "Of the mod");
        assert_eq!(f.app.project_taken(BrowserApp::project_sources), Some(1));

        f.app.tasks.in_background = true;
        f.app.project = super::super::ProjectPanel::default();
        f.app.project_open(root);
        assert!(f.app.project.state.known.is_none());
        let output = panel(&mut f);
        if f.app.project.state.looking() {
            assert_eq!(seen(&output, tr("project.reading")).len(), 1);
        }
        let known = until_known(&mut f);
        assert_eq!(known.status.entries.len(), 1);
        assert_eq!(known.status.entries[0].state, EntryState::Unchanged);
        f.app.project_refresh(&ctx);
        let same = until_known(&mut f);
        assert!(Arc::ptr_eq(&known, &same));

        // An edit made elsewhere: another state of the workspace.
        f.record_text(f.strings(), 1, "Changed since");
        panel(&mut f);
        let known = until_known(&mut f);
        assert_eq!(known.status.entries[0].state, EntryState::OutOfSync);

        // The look at the first project is under way when another is shown.
        f.app.project.state.read_again();
        panel(&mut f);
        f.app.project.filter = "keep across projects".into();
        f.app.project_open(other);
        assert!(f.app.project.state.known.is_none());
        assert!(until_known(&mut f).status.entries.is_empty());
        assert_eq!(f.app.project.filter, "keep across projects");
    }

    #[test]
    fn cancelled_and_outdated_scans_do_not_replace_the_visible_rows() {
        let mut f = fixture("project-pause");
        f.app.project.new_streams = mini::LEVEL.to_owned();
        f.app.project_new(f.base.join("Mod"));
        let known = until_known(&mut f);
        let ctx = f.ctx.clone();
        f.app.tasks.in_background = true;
        f.app.project_refresh(&ctx);
        f.app.project.state.look.as_ref().unwrap().work.cancel();
        let started = Instant::now();
        while f.app.project.state.looking() {
            assert!(started.elapsed() < Duration::from_secs(60));
            f.app.project_looked();
            std::thread::sleep(Duration::from_millis(1));
        }
        panel(&mut f);
        assert!(f.app.project.state.paused && !f.app.project.state.looking());
        assert!(Arc::ptr_eq(
            &known,
            f.app.project.state.known.as_ref().unwrap()
        ));
        f.app.project.state.read_again();
        f.app.project_refresh(&ctx);
        f.app.project.state.read_again();
        while f.app.project.state.looking() {
            assert!(started.elapsed() < Duration::from_secs(60));
            f.app.project_looked();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(Arc::ptr_eq(
            &known,
            f.app.project.state.known.as_ref().unwrap()
        ));
        assert!(!f.app.project.state.paused);
        let fresh = until_known(&mut f);
        assert!(!Arc::ptr_eq(&known, &fresh));
        f.app.project.filter = "impossible filter".into();
        f.app.project_next(&fresh, &EntryState::Unchanged);
        let one = f.app.project.selected.clone();
        assert!(one.is_some() && f.app.project.filter.is_empty());
        f.app.project_next(&fresh, &EntryState::Unchanged);
        assert_ne!(one, f.app.project.selected);
        panel(&mut f);
    }

    /// The rows are those of the entries, by folder and type, and the filter
    /// opens what it finds.
    #[test]
    fn rows_follow_the_filter_and_what_is_open() {
        let mut f = fixture("project-rows");
        f.app.project.new_streams = mini::LEVEL.to_owned();
        f.app.project_new(f.base.join("Mod"));
        let known = until_known(&mut f);
        let count = known.status.entries.len();
        assert!(count > 3);
        let mut open = HashMap::new();
        let closed = rows(&known, "", Scope::All, &Documents::default(), &open);
        assert!(matches!(closed[..], [Row::Folder { open: false, .. }]));
        assert!(
            rows(&known, "", Scope::Changed, &Documents::default(), &open).is_empty(),
            "nothing changed"
        );
        let entries = |rows: &[Row]| (rows.iter()).filter(|r| matches!(r, Row::Entry(_))).count();
        // An empty filter that opens everything: every entry has a name.
        let all = rows(&known, "\n", Scope::All, &Documents::default(), &open);
        assert_eq!(entries(&all), count);
        let one = &known.status.entries[0].id.to_lowercase();
        assert_eq!(
            entries(&rows(&known, one, Scope::All, &Documents::default(), &open)),
            1
        );
        let dir = known.status.entries[0].dir.clone();
        open.insert((dir, None), true);
        let types = rows(&known, "", Scope::All, &Documents::default(), &open);
        assert!(types.len() > 1 && entries(&types) == 0);
    }
}
