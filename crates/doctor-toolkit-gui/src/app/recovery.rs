//! Local recovery of editor drafts. The resource journal is owned by one open
//! project at a time. Only the normal Save command can change the workspace.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use doctor_toolkit::workspace::store::sha256_hex;
use doctor_toolkit_mods::i18n::{tr, trf};
use serde::{Deserialize, Serialize};

use super::dock::{DockOp, Pane};
use super::docs::ResourceDoc;
use super::unsaved::DraftOf;
use super::{BrowserApp, Level};
use crate::views::RecoveryEdit;

const INTERVAL: Duration = Duration::from_secs(3);
const LIMIT: usize = 16 * 1024 * 1024;

#[derive(PartialEq, Eq)]
struct Scope {
    settings: PathBuf,
    game: PathBuf,
    project: Option<PathBuf>,
    project_id: String,
    workspace: PathBuf,
    snapshot: String,
}

impl Scope {
    fn id(&self) -> String {
        let mut bytes = Vec::new();
        for path in [
            Some(&self.game),
            self.project.as_ref(),
            Some(&self.workspace),
        ] {
            if let Some(path) = path {
                let full = std::path::absolute(path).unwrap_or_else(|_| path.clone());
                bytes.extend_from_slice(full.as_os_str().as_encoded_bytes());
            }
            bytes.push(0);
        }
        bytes.extend_from_slice(self.project_id.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(self.snapshot.as_bytes());
        sha256_hex(&bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    key: String,
    viewer: String,
    base: Option<String>,
    edit: RecoveryEdit,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    scope: String,
    entries: Vec<Entry>,
}

impl Journal {
    fn write(self, path: PathBuf) -> Result<Vec<Entry>, String> {
        if self.entries.is_empty() {
            match fs::remove_file(path) {
                Ok(()) => (),
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e.to_string()),
            }
        } else {
            let bytes = serde_json::to_vec(&self).map_err(|e| e.to_string())?;
            if bytes.len() > LIMIT {
                return Err(tr("recovery.large").into());
            }
            doctor_toolkit::atomic::write(&path, &bytes).map_err(|e| e.to_string())?;
        }
        Ok(self.entries)
    }
}

struct Session {
    path: PathBuf,
    id: String,
    _lock: File,
    saved: Vec<Entry>,
    writing: Option<JoinHandle<Result<Vec<Entry>, String>>>,
    /// Entries from an earlier process. Keep them on disk until individually resolved.
    pending: Vec<Entry>,
    preview: Option<Preview>,
    later: bool,
    next: Instant,
    last_error: Option<String>,
    checkpoint: Option<(u64, String)>,
    /// Where a damaged journal was moved to.
    set_aside: Option<PathBuf>,
}

impl Session {
    fn open(scope: &Scope) -> Result<Self, String> {
        Self::at(scope.settings.join("recovery-v1"), scope.id())
    }

    fn at(dir: PathBuf, id: String) -> Result<Self, String> {
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{id}.json"));
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| e.to_string())?;
        let mut set_aside = None;
        let saved = match File::open(&path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take((LIMIT + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                let journal = (bytes.len() <= LIMIT)
                    .then(|| serde_json::from_slice::<Journal>(&bytes).ok())
                    .flatten()
                    .filter(|journal| journal.scope == id);
                match journal {
                    Some(journal) => journal.entries,
                    // Kept for its owner under another name: drafts typed
                    // from now on need a journal too.
                    None => {
                        set_aside = Some(Self::put_aside(&path).map_err(|e| e.to_string())?);
                        Vec::new()
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self {
            checkpoint: Self::stat(&path),
            path,
            id,
            _lock: lock,
            pending: saved.clone(),
            saved,
            writing: None,
            preview: None,
            later: false,
            next: Instant::now() + INTERVAL,
            last_error: None,
            set_aside,
        })
    }

    /// Moves the journal at `path`, which cannot be read, to a free name
    /// next to it.
    fn put_aside(path: &std::path::Path) -> std::io::Result<PathBuf> {
        let free = (1..)
            .map(|n| path.with_extension(format!("damaged-{n}.json")))
            .find(|to| !to.exists())
            .expect("a free number");
        fs::rename(path, &free)?;
        Ok(free)
    }

    fn stat(path: &std::path::Path) -> Option<(u64, String)> {
        let metadata = fs::metadata(path).ok()?;
        Some((
            metadata.len(),
            doctor_toolkit::report::timestamp(metadata.modified().ok()?),
        ))
    }

    fn status(&self, ui: &mut egui::Ui) {
        let bytes = self.checkpoint.as_ref().map_or(0, |c| c.0);
        ui.add(
            egui::ProgressBar::new(bytes as f32 / LIMIT as f32)
                .text(trf("recovery.used", &[("size", &bytes.div_ceil(1024))])),
        );
        if let Some((_, time)) = &self.checkpoint {
            ui.label(trf("recovery.saved", &[("time", time)]));
        }
        if let Some(error) = &self.last_error {
            ui.colored_label(crate::changes_view::CONFLICT, error);
        }
        if self.writing.is_some() {
            ui.label(tr("recovery.writing"));
        }
    }

    fn finish(&mut self) -> Result<(), String> {
        if let Some(worker) = self.writing.take() {
            self.saved = worker.join().map_err(|_| tr("recovery.worker"))??;
            self.checkpoint = Self::stat(&self.path);
        }
        Ok(())
    }

    fn update(&mut self, mut edits: Vec<Entry>, wait: bool) -> Result<(), String> {
        let failed = self.finish().err();
        // The last write before leaving still has to be made.
        if let Some(error) = failed.as_ref().filter(|_| !wait) {
            return Err(error.clone());
        }
        // Never replace a postponed draft with a newer edit of the same key.
        edits.extend(self.pending.iter().cloned());
        if edits == self.saved && failed.is_none() {
            return Ok(());
        }
        let journal = Journal {
            scope: self.id.clone(),
            entries: edits,
        };
        let path = self.path.clone();
        if wait {
            self.saved = journal.write(path)?;
            self.checkpoint = Self::stat(&self.path);
        } else {
            self.writing = Some(
                std::thread::Builder::new()
                    .name("draft-recovery".into())
                    .spawn(move || journal.write(path))
                    .map_err(|e| e.to_string())?,
            );
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Never release this project's lock under an outstanding rename.
        let _ = self.finish();
    }
}

#[derive(Default)]
pub(super) struct Recovery {
    scope: Option<Scope>,
    session: Option<Session>,
    // Script files outlive game and workspace switches.
    graph: Option<Session>,
    graph_dir: Option<PathBuf>,
    graph_attempted: bool,
    /// When to try again what could not be opened: another window of the
    /// editor may hold it, and closes in time.
    retry: Option<Instant>,
    graph_retry: Option<Instant>,
}

/// Whether the time of another try has come.
fn due(retry: Option<Instant>) -> bool {
    retry.is_some_and(|at| at <= Instant::now())
}

impl Recovery {
    fn journals(&self) -> impl Iterator<Item = &Session> {
        self.session.iter().chain(self.graph.iter())
    }

    fn pending(&mut self) -> Option<&mut Session> {
        self.session
            .iter_mut()
            .chain(self.graph.iter_mut())
            .find(|s| !s.pending.is_empty() && !s.later)
    }
}

struct Preview {
    current: String,
    editable: bool,
    draft: String,
    full_draft: String,
}

impl Preview {
    /// Limit text layout even for a large script. Centre the excerpt near
    /// the first difference; copying and recovery always use all the text.
    fn new(current: String, full_draft: String, editable: bool) -> Self {
        let common = current
            .bytes()
            .zip(full_draft.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let excerpt = |text: &str| {
            const MAX: usize = 8192;
            if text.len() <= MAX {
                return text.to_owned();
            }
            let mut start = common.saturating_sub(1024);
            while !text.is_char_boundary(start) {
                start -= 1;
            }
            let mut end = (start + MAX).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            format!(
                "{}{}{}",
                if start == 0 { "" } else { "… " },
                &text[start..end],
                if end == text.len() { "" } else { " …" }
            )
        };
        Self {
            current: excerpt(&current),
            draft: excerpt(&full_draft),
            editable,
            full_draft,
        }
    }
}

impl BrowserApp {
    fn recovery_scope(&self) -> Option<Scope> {
        let game = self.game.as_ref()?;
        Some(Scope {
            settings: self.store.dir.clone()?,
            game: game.root().to_owned(),
            project: self.document.as_ref().map(|d| d.root.clone()),
            project_id: self
                .document
                .as_ref()
                .map(|d| d.id.clone())
                .unwrap_or_default(),
            workspace: self.workspace_dir()?,
            snapshot: game
                .database()
                .map_or("", |db| db.snapshot_sha256())
                .to_owned(),
        })
    }

    pub(super) fn recovery_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(tr("recovery.journals"), |ui| {
            ui.set_min_width(245.);
            if self.recovery.journals().next().is_none() {
                ui.label(tr("recovery.empty"));
            }
            for (name, session) in [
                ("recovery.resources", &mut self.recovery.session),
                ("recovery.graph", &mut self.recovery.graph),
            ] {
                if let Some(s) = session {
                    ui.strong(tr(name));
                    s.status(ui);
                    if s.later && ui.button(tr("recovery.review")).clicked() {
                        s.preview = None;
                        s.later = false;
                        ui.close();
                    }
                }
            }
        });
    }

    fn open_graph_recovery(&mut self) {
        let changed = self.recovery.graph_dir != self.store.dir;
        if changed {
            self.recovery.graph_dir = self.store.dir.clone();
            self.recovery.graph = None;
            self.recovery.graph_attempted = false;
            self.recovery.graph_retry = None;
        }
        let again = due(self.recovery.graph_retry);
        if (!self.recovery.graph_attempted || again)
            && let Some(dir) = &self.store.dir
            && (self.script_editor.has_unsaved_edits()
                || ((changed || again) && dir.join("recovery-v1/visual-script.json").exists()))
        {
            self.recovery.graph_attempted = true;
            self.recovery.graph_retry = None;
            match Session::at(dir.join("recovery-v1"), "visual-script".into()) {
                Ok(s) => {
                    self.tell_set_aside(&s);
                    self.recovery.graph = Some(s);
                }
                Err(error) => {
                    self.recovery.graph_retry = Some(Instant::now() + INTERVAL);
                    if !again {
                        self.notify(
                            Level::Warning,
                            trf("recovery.graph_open", &[("error", &error)]),
                        );
                    }
                }
            }
        }
    }

    fn open_recovery(&mut self) {
        self.open_graph_recovery();
        let scope = self.recovery_scope();
        let again = scope == self.recovery.scope;
        if again && !due(self.recovery.retry) {
            return;
        }
        self.recovery.scope = scope;
        self.recovery.session = None;
        self.recovery.retry = None;
        if let Some(scope) = &self.recovery.scope {
            match Session::open(scope) {
                Ok(session) => {
                    self.tell_set_aside(&session);
                    self.recovery.session = Some(session);
                }
                Err(error) => {
                    self.recovery.retry = Some(Instant::now() + INTERVAL);
                    if !again {
                        self.notify(Level::Warning, trf("recovery.open", &[("error", &error)]));
                    }
                }
            }
        }
    }

    fn tell_set_aside(&mut self, session: &Session) {
        if let Some(path) = &session.set_aside {
            self.notify(
                Level::Warning,
                trf("recovery.set_aside", &[("path", &path.display())]),
            );
        }
    }

    fn recovery_edits(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        for unsaved in self.unsaved_documents() {
            let (key, base, views) = match &unsaved.of {
                DraftOf::Parked(key) => {
                    let Some(p) = self.parked.iter().find(|p| p.key == *key) else {
                        continue;
                    };
                    (key, &p.recovery_base, &p.views)
                }
                of => {
                    let Some(doc) = self.draft(of) else { continue };
                    let Some(key) = &doc.key else { continue };
                    let base = if doc.conflict.is_some() {
                        &None
                    } else {
                        &doc.recovery_base
                    };
                    (key, base, &doc.views)
                }
            };
            for (viewer, view) in views {
                if view.has_unsaved_edits()
                    && let Some(edit) = view.recovery_edit()
                {
                    entries.push(Entry {
                        key: key.to_string(),
                        viewer: (*viewer).into(),
                        base: base.clone(),
                        edit,
                    });
                }
            }
        }
        entries
    }

    pub(super) fn checkpoint_drafts(&mut self, wait: bool) {
        self.open_graph_recovery();
        let resources = (self.recovery.session.is_some()
            && self.recovery.scope == self.recovery_scope())
        .then(|| self.recovery_edits());
        let graph = self.recovery.graph.as_ref().map(|_| {
            self.script_editor
                .recovery_edit()
                .map(|edit| Entry {
                    key: "visual-script".into(),
                    viewer: "graph".into(),
                    base: None,
                    edit,
                })
                .into_iter()
                .collect()
        });
        let mut errors = Vec::new();
        for (session, edits) in [
            (&mut self.recovery.session, resources),
            (&mut self.recovery.graph, graph),
        ] {
            if let (Some(s), Some(edits)) = (session, edits)
                && let Some(message) = Self::checkpoint_journal(s, edits, wait)
            {
                errors.push(message);
            }
        }
        for message in errors {
            self.notify(Level::Warning, message);
        }
    }

    fn checkpoint_journal(session: &mut Session, edits: Vec<Entry>, wait: bool) -> Option<String> {
        session.next = Instant::now() + INTERVAL;
        match session.update(edits, wait) {
            Err(error) if session.last_error.as_ref() != Some(&error) => {
                session.last_error = Some(error.clone());
                return Some(trf("recovery.failed", &[("error", &error)]));
            }
            Ok(()) if session.writing.is_none() => session.last_error = None,
            _ => (),
        }
        None
    }

    /// Build a separate, fresh view. Never consume a parked draft, replace
    /// another unsaved edit or trust the comparison shown a frame earlier.
    fn recovery_target(&mut self, entry: &Entry) -> Option<(ResourceDoc, String, bool)> {
        if self.unsaved_documents().iter().any(|u| {
            let key = match &u.of {
                DraftOf::Parked(k) => Some(k),
                of => self.draft(of).and_then(|d| d.key.as_ref()),
            };
            key.is_some_and(|k| k.to_string() == entry.key)
        }) {
            return None;
        }
        let loc = self.locate_key(&entry.key)?;
        let doc = self.load_doc(loc, None);
        if doc.key.as_ref()?.to_string() != entry.key {
            return None;
        }
        let (_, view) = doc.views.iter().find(|(id, _)| *id == entry.viewer)?;
        let (current, compatible) = view.recovery_compare(&entry.edit)?;
        let editable = compatible && entry.base.is_some() && doc.recovery_base == entry.base;
        Some((doc, current, editable))
    }

    fn resolve_recovery(&mut self, restore: bool) {
        let Some(session) = self.recovery.pending() else {
            return;
        };
        let graph = session.id == "visual-script";
        let entry = session.pending.last().unwrap().clone();
        session.preview = None;
        if restore && graph {
            let Some((_, Some(editor))) = self.script_editor.recovery_target(&entry.edit) else {
                return;
            };
            self.script_editor = editor;
            self.dock_ops.push(DockOp::Open(Pane::Script));
        } else if restore {
            let Some((mut doc, _, true)) = self.recovery_target(&entry) else {
                return;
            };
            let Some((_, view)) = doc.views.iter_mut().find(|(id, _)| *id == entry.viewer) else {
                return;
            };
            if !view.recover(&entry.edit) {
                return;
            }
            let id = self.new_pane_id();
            self.dock_ops
                .push(DockOp::Open(Pane::Resource { id, key: entry.key }));
            self.docs.insert(id, doc);
        }
        self.recovery.pending().unwrap().pending.pop();
        self.checkpoint_drafts(true);
    }

    pub(super) fn recovery_window(&mut self, ctx: &egui::Context) {
        // Another project is about to take over: what is typed now is asked
        // about when it does ([`super::unsaved::Leave::GameRead`]).
        if self.quitting || self.pending_document.is_some() {
            return;
        }
        // A task takes the workspace, never the drafts. Copying a game can
        // take minutes, and what is typed meanwhile is kept as at any other
        // time. Only the offer to restore waits.
        self.open_recovery();
        let now = Instant::now();
        let retries = [self.recovery.retry, self.recovery.graph_retry];
        if let Some(at) = retries.into_iter().flatten().min() {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
        let Some(next) = self.recovery.journals().map(|s| s.next).min() else {
            return;
        };
        let remaining = next.saturating_duration_since(now);
        if remaining.is_zero()
            && self
                .recovery
                .journals()
                .all(|s| s.writing.as_ref().is_none_or(|t| t.is_finished()))
        {
            self.checkpoint_drafts(false);
            ctx.request_repaint_after(INTERVAL);
        } else {
            ctx.request_repaint_after(remaining.max(Duration::from_millis(100)));
        }
        if self.job.is_some() || self.question.is_some() {
            return;
        }
        let Some(session) = self.recovery.pending() else {
            return;
        };
        if session.preview.is_none() {
            let entry = session.pending.last().unwrap().clone();
            let comparison = if session.id == "visual-script" {
                self.script_editor
                    .recovery_target(&entry.edit)
                    .map(|(current, editor)| (current, editor.is_some()))
            } else {
                self.recovery_target(&entry)
                    .map(|(_, current, editable)| (current, editable))
            };
            let (current, editable) =
                comparison.unwrap_or_else(|| (tr("recovery.unavailable").into(), false));
            self.recovery.pending().unwrap().preview =
                Some(Preview::new(current, entry.edit.preview(), editable));
        }
        let session = self.recovery.pending().unwrap();
        let preview = session.preview.as_ref().unwrap();
        let key = &session.pending.last().unwrap().key;
        let mut choice = None;
        let mut later = false;
        let modal = egui::Modal::new(egui::Id::unique("recovery")).show(ctx, |ui| {
            ui.set_width(640.0_f32.min(ctx.content_rect().width() * 0.88));
            ui.heading(tr("recovery.title"));
            if session.id == "visual-script" {
                ui.label(tr("recovery.untitled"));
            } else {
                ui.monospace(key);
            }
            session.status(ui);
            if preview.editable {
                ui.label(tr("recovery.hint"));
            } else {
                ui.colored_label(crate::changes_view::CONFLICT, tr("recovery.conflict"));
            }
            egui::ScrollArea::vertical()
                .id_salt(key)
                .max_height(ctx.content_rect().height() * 0.44)
                .show(ui, |ui| {
                    ui.columns(2, |cols| {
                        cols[0].strong(tr("recovery.current"));
                        cols[0].monospace(&preview.current);
                        cols[1].strong(tr("recovery.draft"));
                        cols[1].monospace(&preview.draft);
                    });
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(preview.editable, egui::Button::new(tr("recovery.restore")))
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui.button(tr("recovery.copy")).clicked() {
                    ctx.copy_text(preview.full_draft.clone());
                }
                if ui.button(tr("recovery.discard")).clicked() {
                    choice = Some(false);
                }
                later = ui.button(tr("recovery.later")).clicked();
            });
        });
        if let Some(restore) = choice {
            self.resolve_recovery(restore);
        } else if later || modal.should_close() {
            self.recovery.pending().unwrap().later = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{Fixture, fixture, headless};
    use crate::app::unsaved::{Answer, Leave};
    use crate::settings::Store;

    fn start(name: &str) -> Fixture {
        let mut f = fixture(name);
        f.app.store.dir = Some(f.base.join("settings"));
        f.app
            .new_document(&f.base.join("first"), false, &f.ctx)
            .unwrap();
        f.app.open_recovery();
        f
    }

    fn interrupt(f: &mut Fixture) -> PathBuf {
        interrupt_with(f, "draft")
    }

    fn interrupt_with(f: &mut Fixture, text: &str) -> PathBuf {
        f.type_in_tab(text);
        assert!(!f.app.recovery.session.as_ref().unwrap().path.exists());
        f.app.recovery.session.as_mut().unwrap().next = Instant::now();
        f.frame();
        let session = f.app.recovery.session.as_mut().unwrap();
        session.finish().unwrap();
        let path = session.path.clone();
        assert!(path.exists());
        // Drop the entire editor without a Quit / Save / Discard decision.
        let (ctx, app) = headless(Store {
            dir: f.app.store.dir.clone(),
        });
        f.app = app;
        f.ctx = ctx;
        f.app.settings.game_mut(&f.game_dir()).skip_first_run = true;
        f.app.level_preset_used = true;
        f.open(&f.game_dir());
        path
    }

    fn reopen(f: &mut Fixture) {
        f.app.open_document(f.base.join("first"), &f.ctx);
        f.wait();
        f.frame();
        assert_eq!(f.app.recovery.session.as_ref().unwrap().pending.len(), 1);
    }

    /// Exit with the file lock held. No GUI shutdown, destructor, or manual
    /// checkpoint gets a chance to write the draft or release the lock.
    #[test]
    fn restart_after_process_exit_recovers_the_completed_checkpoint() {
        const CHILD: &str = "DOCTOR_TOOLKIT_TEST_DRAFT_CHILD";
        const NAME: &str = "recovery-exit";
        if std::env::var_os(CHILD).is_some() {
            let mut f = start(NAME);
            f.type_in_tab("после сбоя");
            f.app.recovery.session.as_mut().unwrap().next = Instant::now();
            f.frame();
            let session = f.app.recovery.session.as_mut().unwrap();
            session.finish().unwrap();
            assert!(session.path.is_file());
            std::process::exit(76);
        }
        let mut process = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "app::recovery::tests::restart_after_process_exit_recovers_the_completed_checkpoint"])
            .env(CHILD,"1").spawn().unwrap();
        let base = crate::app::shell_tests::fixture_root(NAME, process.id());
        assert_eq!(process.wait().unwrap().code(), Some(76));
        let (ctx, app) = headless(Store {
            dir: Some(base.join("settings")),
        });
        let mut f = Fixture { base, ctx, app };
        f.app.settings.game_mut(&f.game_dir()).skip_first_run = true;
        f.app.level_preset_used = true;
        f.open(&f.game_dir());
        reopen(&mut f);
        let before = f.table(f.strings());
        f.app.resolve_recovery(true);
        f.app.apply_dock_ops();
        assert!(
            f.app.recovery_edits()[0]
                .edit
                .preview()
                .contains("после сбоя")
        );
        assert_eq!(f.table(f.strings()), before);
        assert!(f.labels().is_empty());
    }

    #[test]
    fn graph_and_material_survive_abrupt_exit_as_unsaved_edits() {
        use doctor_toolkit::testing as mini;
        const NAME: &str = "recovery-graph-material";
        const CHILD: &str = "DOCTOR_TOOLKIT_TEST_GRAPH_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let mut f = start(NAME);
            f.app.script_editor.rename_for_test("visual_draft");
            let id = f.app.open_resource_tab(f.at(mini::LEVEL, mini::MATERIAL));
            f.app.apply_dock_ops();
            let doc = f.app.docs.get_mut(&id).unwrap();
            let view = &mut doc
                .views
                .iter_mut()
                .find(|(name, _)| *name == "material")
                .unwrap()
                .1;
            assert!(view.recover(&RecoveryEdit::Material {
                values: vec![("g_BaseSampler".into(), "000000ab".into())],
                this_stream_only: true
            }));
            f.app.checkpoint_drafts(false);
            for s in [&mut f.app.recovery.session, &mut f.app.recovery.graph] {
                let s = s.as_mut().unwrap();
                s.finish().unwrap();
                assert!(
                    s.checkpoint
                        .as_ref()
                        .is_some_and(|(len, date)| *len > 0 && !date.is_empty())
                );
            }
            std::process::exit(75);
        }
        let mut process = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::recovery::tests::graph_and_material_survive_abrupt_exit_as_unsaved_edits",
            ])
            .env(CHILD, "1")
            .spawn()
            .unwrap();
        let base = crate::app::shell_tests::fixture_root(NAME, process.id());
        assert_eq!(process.wait().unwrap().code(), Some(75));
        let (ctx, app) = headless(Store {
            dir: Some(base.join("settings")),
        });
        let mut f = Fixture { ctx, app, base };
        f.app.settings.game_mut(&f.game_dir()).skip_first_run = true;
        f.app.level_preset_used = true;
        f.open(&f.game_dir());
        reopen(&mut f);
        let loc = f.at(mini::LEVEL, mini::MATERIAL);
        let before = f.app.current_data(loc).unwrap().to_vec();
        let existing = f.app.open_resource_tab(loc);
        f.app.apply_dock_ops();
        f.app.resolve_recovery(true);
        f.app.apply_dock_ops();
        assert_eq!(f.app.docs.values().filter(|d| d.loc == loc).count(), 2);
        assert!(f.app.docs.contains_key(&existing));
        assert!(
            f.app
                .recovery_edits()
                .iter()
                .any(|e| e.edit.preview().contains("000000ab"))
        );
        let original = f.app.script_editor.graph().name.clone();
        f.app.script_editor.rename_for_test("other");
        f.app.resolve_recovery(true);
        assert_eq!(f.app.script_editor.graph().name, "other");
        assert_eq!(f.app.recovery.graph.as_ref().unwrap().pending.len(), 1);
        f.app.discard_document(&DraftOf::Script);
        f.app.resolve_recovery(true);
        f.app.apply_dock_ops();
        assert!(f.app.script_editor.path.is_none());
        assert_eq!(f.app.script_editor.graph().name, "visual_draft");
        f.app.script_editor.undo();
        assert_eq!(f.app.script_editor.graph().name, original);
        f.app.discard_document(&DraftOf::Script);
        f.app.checkpoint_drafts(true);
        assert!(f.app.recovery.graph.as_ref().unwrap().checkpoint.is_none());
        assert_eq!(f.app.current_data(loc).unwrap(), before);
        assert!(f.labels().is_empty());
    }

    #[test]
    fn interruption_offers_an_unsaved_tab_only_in_its_project() {
        let mut f = start("recovery-open");
        let before = f.table(f.strings());
        let path = interrupt(&mut f);
        f.app
            .new_document(&f.base.join("second"), false, &f.ctx)
            .unwrap();
        f.frame();
        assert!(f.app.recovery.session.as_ref().unwrap().pending.is_empty());
        assert!(path.exists());
        reopen(&mut f);
        assert!(f.app.unsaved_documents().is_empty());
        f.app.resolve_recovery(true);
        f.app.apply_dock_ops();
        let edits = f.app.recovery_edits();
        assert_eq!(edits.len(), 1);
        assert!(edits[0].edit.preview().contains("draft"));
        assert_eq!(f.table(f.strings()), before);
        assert!(f.labels().is_empty());
        assert!(path.exists());
        f.app.leave(Leave::CloseDocument, &f.ctx);
        f.app.answer_unsaved(Answer::Save, &f.ctx);
        assert!(!path.exists());
        f.app.open_document(f.base.join("first"), &f.ctx);
        f.wait();
        let table = f.table(f.strings());
        assert_eq!(table.strings[0][table.find(1).unwrap()], "draft");
    }

    #[test]
    fn declining_does_not_change_the_original_or_leave_a_prompt() {
        let mut f = start("recovery-decline");
        let before = f.table(f.strings());
        let path = interrupt(&mut f);
        reopen(&mut f);
        f.app.resolve_recovery(false);
        assert!(!path.exists());
        assert!(f.app.unsaved_documents().is_empty());
        assert_eq!(f.table(f.strings()), before);
        assert!(f.labels().is_empty());
        f.app.recovery = Recovery::default();
        f.frame();
        assert!(f.app.recovery.session.as_ref().unwrap().pending.is_empty());
    }

    #[test]
    fn rechecks_the_source_on_accept_and_preserves_a_deferred_conflict() {
        let mut f = start("recovery-conflict");
        let path = interrupt(&mut f);
        reopen(&mut f);
        let loc = f.strings();
        let row = f.table(loc).find(1).unwrap();
        f.record_text(loc, row, "elsewhere");
        f.app.resolve_recovery(true);
        f.frame();
        let session = f.app.recovery.session.as_mut().unwrap();
        let preview = session.preview.as_ref().unwrap();
        assert!(!preview.editable);
        assert!(preview.current.contains("elsewhere"));
        assert!(preview.draft.contains("draft"));
        session.later = true;
        f.app.checkpoint_drafts(true);
        assert!(path.exists());
        assert!(f.app.unsaved_documents().is_empty());
        assert_eq!(f.table(loc).strings[0][row], "elsewhere");
        f.type_in_tab("new unsaved edit");
        f.app.resolve_recovery(true);
        assert!(
            f.app.recovery_edits()[0]
                .edit
                .preview()
                .contains("new unsaved edit")
        );
    }

    #[test]
    fn preview_bounds_layout_without_truncating_the_recovered_text() {
        let prefix = "ю".repeat(10_000);
        let source = format!("{prefix} old");
        let draft = format!("{prefix} новое{}", "д".repeat(10_000));
        let preview = Preview::new(source, draft.clone(), true);
        assert!(preview.current.ends_with("old"));
        assert!(preview.draft.contains("новое"));
        assert!(preview.draft.len() < 8210);
        assert_eq!(preview.full_draft, draft);
    }

    #[test]
    fn parked_and_conflicted_edits_survive_for_manual_comparison() {
        let mut f = start("recovery-parked");
        let id = f.type_in_tab("mine");
        let loc = f.strings();
        let row = f.table(loc).find(1).unwrap();
        f.record_text(loc, row, "elsewhere");
        let doc = f.app.docs.remove(&id).unwrap();
        assert!(doc.conflict.is_some());
        f.app.park(doc);
        f.app.checkpoint_drafts(true);
        let saved = &f.app.recovery.session.as_ref().unwrap().saved;
        assert_eq!(saved.len(), 1);
        assert!(saved[0].edit.preview().contains("mine"));
        assert!(saved[0].base.is_none());
    }

    #[test]
    fn ordinary_discard_waits_for_the_writer_before_exit() {
        let mut f = start("recovery-exit");
        let path = f.app.recovery.session.as_ref().unwrap().path.clone();
        f.type_in_tab("mine");
        f.app.checkpoint_drafts(false);
        f.app.leave(Leave::Quit, &f.ctx);
        f.app.answer_unsaved(Answer::Discard, &f.ctx);
        assert!(f.app.quitting);
        assert!(!path.exists());
    }

    /// A background write that failed (a full disk) does not stop the
    /// removal of what the user declined.
    #[test]
    fn declined_drafts_go_after_a_failed_background_write() {
        let mut f = start("recovery-failed-write");
        f.type_in_tab("mine");
        f.app.checkpoint_drafts(true);
        let session = f.app.recovery.session.as_mut().unwrap();
        let path = session.path.clone();
        assert!(path.exists());
        session.writing = Some(std::thread::spawn(|| Err("disk is full".to_owned())));
        f.app.leave(Leave::Quit, &f.ctx);
        f.app.answer_unsaved(Answer::Discard, &f.ctx);
        assert!(f.app.quitting);
        assert!(!path.exists());
        let session = f.app.recovery.session.as_ref().unwrap();
        assert_eq!(session.last_error, None);
    }

    #[test]
    fn a_second_writer_or_damaged_file_cannot_clobber_a_journal() {
        let mut f = start("recovery-lock");
        let mut scope = f.app.recovery_scope().unwrap();
        assert!(Session::open(&scope).is_err());
        let id = scope.id();
        scope.snapshot = "other".into();
        assert_ne!(scope.id(), id);
        scope.snapshot.clear();
        scope.project_id.push_str("-other");
        assert_ne!(scope.id(), id);
        let path = f.app.recovery.session.as_ref().unwrap().path.clone();
        f.app.recovery = Recovery::default();
        fs::write(&path, b"{").unwrap();
        f.app.open_recovery();
        f.type_in_tab("do not overwrite the damaged journal");
        f.app.checkpoint_drafts(true);
        let aside = path.with_extension("damaged-1.json");
        assert_eq!(fs::read(aside).unwrap(), b"{");
        // The new draft has a journal of its own.
        let saved: Journal = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved.entries.len(), 1);
    }

    #[test]
    fn a_journal_held_by_another_window_is_taken_when_it_closes() {
        let mut f = start("recovery-retry");
        let other = f.app.recovery.session.take();
        f.app.recovery = Recovery::default();
        f.app.open_recovery();
        assert!(f.app.recovery.session.is_none());
        drop(other);
        // Not on every frame.
        f.app.open_recovery();
        assert!(f.app.recovery.session.is_none());
        f.app.recovery.retry = Some(Instant::now());
        f.app.open_recovery();
        assert!(f.app.recovery.session.is_some() && f.app.recovery.retry.is_none());
    }

    /// Edits typed while a task works (F5 copies a game for minutes) are
    /// kept as at any other time; the offer to restore waits for its end.
    #[test]
    fn drafts_are_kept_while_a_task_runs() {
        use crate::app::tasks::Touches;
        let mut f = start("recovery-task");
        let before = f.table(f.strings());
        f.app.tasks.in_background = true;
        let (go, wait) = std::sync::mpsc::channel::<()>();
        assert!(f.app.run_on_workspace(
            "held".into(),
            Touches::Nothing,
            move |_, _| {
                let _ = wait.recv();
                Ok(())
            },
            |_, _| {},
        ));
        let path = interrupt_with(&mut f, "typed during the task");
        drop(go);
        reopen(&mut f);
        f.app.recovery.session.as_mut().unwrap().preview = None;
        f.app.tasks.in_background = true;
        let (go_on, held) = std::sync::mpsc::channel::<()>();
        f.app.run_task(
            "held again".into(),
            Touches::Nothing,
            move || {
                let _ = held.recv();
                Ok(())
            },
            |_, _| {},
        );
        f.frame();
        let session = f.app.recovery.session.as_ref().unwrap();
        assert!(session.preview.is_none(), "the offer waits for the task");
        go_on.send(()).unwrap();
        f.wait();
        f.frame();
        let session = f.app.recovery.session.as_ref().unwrap();
        assert!(session.preview.as_ref().unwrap().editable);
        f.app.resolve_recovery(true);
        f.app.apply_dock_ops();
        let edits = f.app.recovery_edits();
        assert!(edits[0].edit.preview().contains("typed during the task"));
        assert_eq!(f.table(f.strings()), before);
        assert!(path.exists());
    }

    /// While another project is being opened nothing is written; when
    /// reading its game ends in a panic, the drafts are kept again.
    #[test]
    fn a_project_being_opened_holds_the_journal_only_until_it_fails() {
        let mut f = start("recovery-failed-open");
        let path = f.app.recovery.session.as_ref().unwrap().path.clone();
        f.type_in_tab("mine");
        let project = doctor_toolkit::project::Project::open(f.base.join("first")).unwrap();
        f.app.pending_document = Some(project);
        f.app.recovery.session.as_mut().unwrap().next = Instant::now();
        f.frame();
        assert!(f.app.recovery.session.as_ref().unwrap().writing.is_none());
        assert!(!path.exists());
        let failed = crate::jobs::JobResult::Failed {
            label: "open".into(),
            message: "panic".into(),
        };
        f.app.job_ended(failed, &f.ctx.clone());
        assert!(f.app.pending_document.is_none());
        f.frame();
        f.app.recovery.session.as_mut().unwrap().finish().unwrap();
        assert!(path.exists());
    }
}
