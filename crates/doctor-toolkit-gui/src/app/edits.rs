//! Workspace integration of the browser: edits are recorded in the workspace,
//! views show the workspace version, and the Changes panel applies them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::resource::texture::TexturePair;
use doctor_toolkit::restore::{self, Changed};
use doctor_toolkit::workspace::{ApplyOptions, ChangeState, ResourceKey, Workspace, WorkspaceLock};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;

use super::tasks::{Ended, Touches};
use super::{BrowserApp, FileSel, Level};
use crate::changes_view::{APPLIED, CONFLICT, ChangesAction, PENDING};
use crate::nav::Location;
use crate::views::ViewAction;

/// How the editor names itself to programs that find the workspace locked.
const LOCK_HOLDER: &str = doctor_toolkit::bridge::EDITOR;

impl BrowserApp {
    /// Opens the game's workspace if it has one; it is created on the first edit.
    pub(super) fn open_workspace(&mut self) {
        self.load_workspace();
        self.refresh_status();
        // Another workspace: other edits, made on what they were made on.
        self.check_stale();
    }

    /// The folder of the workspace the editor works with: the one it was
    /// given ([`Self::workspace_at`]), else the game's own. Every part of
    /// the editor that opens the workspace or reads beside it takes the
    /// folder from here. `None` without a game.
    pub(super) fn workspace_dir(&self) -> Option<PathBuf> {
        let game = self.game.as_ref()?;
        Some(match &self.workspace_at {
            // Not relative to wherever the editor was started from.
            Some(dir) => std::path::absolute(dir).unwrap_or_else(|_| dir.clone()),
            None if game.is_database() => return None,
            None => Workspace::default_dir(game.root()),
        })
    }

    /// The workspace of the open game as it is on disk, or a new one that
    /// is not saved: for reading when the editor has none open yet.
    pub(super) fn workspace_for_reading(&self) -> Result<Workspace, String> {
        let game = self.game.as_ref().ok_or(tr("edits.no_game"))?;
        let dir = self.workspace_dir();
        if game.is_database() && dir.is_none() {
            return Err(tr("unique.readonly").to_owned());
        }
        Workspace::for_game(game, dir.as_deref()).map_err(|e| e.to_string())
    }

    /// [`Self::open_workspace`] without comparing it with the game.
    pub(super) fn load_workspace(&mut self) {
        self.workspace = None;
        self.ws_lock = None;
        self.ws_status = None;
        let Some(dir) = self.workspace_dir() else {
            return;
        };
        self.ws_seen = Workspace::stamp(&dir);
        if Workspace::exists(&dir) {
            match WorkspaceLock::acquire(&dir, LOCK_HOLDER) {
                Ok(lock) => self.ws_lock = Some(lock),
                // Edits take the lock later (`workspace_mut`).
                Err(error) => {
                    self.notify(
                        Level::Warning,
                        trf("edits.workspace_busy", &[("error", &error)]),
                    );
                }
            }
            match self.workspace_for_reading() {
                Ok(ws) => self.workspace = Some(ws),
                Err(error) => self.notify(
                    Level::Error,
                    trf("edits.cannot_open_workspace", &[("error", &error)]),
                ),
            }
        }
    }

    /// Follows a workspace the editor does not hold: one another program
    /// has just made, or writes. Its edits come into the views as those of
    /// the editor do.
    pub(super) fn follow_workspace(&mut self, ctx: &egui::Context) {
        const EVERY: Duration = Duration::from_secs(1);
        if self.ws_lock.is_some() || self.bridge.lent {
            return;
        }
        let Some(dir) = self.workspace_dir() else {
            return;
        };
        ctx.request_repaint_after(EVERY);
        if self.ws_looked.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        self.ws_looked = Some(Instant::now());
        let stamp = Workspace::stamp(&dir);
        if stamp.is_none() || stamp == self.ws_seen {
            return;
        }
        if WorkspaceLock::acquire(&dir, LOCK_HOLDER).is_ok() {
            self.load_workspace();
        } else {
            // The other program is still at it: its edits are shown, the
            // first edit here takes the lock.
            let Ok(ws) = Workspace::open_read_only(&dir) else {
                return;
            };
            self.ws_seen = stamp;
            self.workspace = Some(ws);
        }
        self.check_stale();
        self.refresh_views(None);
        self.reload_cine();
        if let Some(label) = self.workspace.as_ref().and_then(|ws| ws.undo_label()) {
            let label = label.to_owned();
            self.notify(Level::Info, trf("bridge.recorded", &[("label", &label)]));
        }
    }

    /// Compares the workspace with the game again and updates the marks.
    pub(super) fn refresh_status(&mut self) {
        // A stream or a resource of a new stream came or went: the game the
        // views show lists the new streams as they are now.
        self.restage();
        self.ops_seen = self.history_place();
        self.changes.invalidate();
        self.ws_status = match (&self.game, &self.workspace) {
            (Some(game), Some(ws)) => match ws.status(game) {
                Ok(status) => Some(status),
                Err(error) => {
                    self.notify(
                        Level::Error,
                        trf("edits.cannot_compare", &[("error", &error)]),
                    );
                    None
                }
            },
            _ => None,
        };
        self.prune_stale();
        self.mark_changed_rows();
    }

    /// Where the history of the workspace is: how many operations are in
    /// effect and the number of the last one.
    pub(super) fn history_place(&self) -> (usize, u64) {
        self.workspace.as_ref().map_or((0, 0), |ws| {
            let last = ws.head().checked_sub(1).map(|i| ws.operations()[i].seq);
            (ws.head(), last.unwrap_or(0))
        })
    }

    /// Finds the resources of the open streams that the workspace changes.
    pub(super) fn mark_changed_rows(&mut self) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let ids: Vec<u64> = self.streams.keys().copied().collect();
        for id in ids {
            let Some(index) = self
                .streams
                .get(&id)
                .and_then(|t| t.stream.as_ref())
                .map(|s| s.game_index)
            else {
                continue;
            };
            let file = self.files.get(&game, index).ok();
            let Some(stream) = self.streams.get_mut(&id).and_then(|t| t.stream.as_mut()) else {
                continue;
            };
            stream.changed.clear();
            let (Some(ws), Some(file)) = (&self.workspace, file) else {
                continue;
            };
            let name = game.streams()[index].stream_name();
            for change in ws.changes().filter(|c| c.key.stream == name) {
                if let Some(i) = change.key.find_in(file.layout()) {
                    stream.changed.insert(i);
                }
            }
        }
    }

    /// The workspace key of a resource.
    pub(super) fn key_of(&self, loc: Location) -> Option<ResourceKey> {
        let game = self.game.as_ref()?;
        let header = match self.files.peek(loc.stream) {
            Some(file) => file.layout().resources.get(loc.resource)?.header,
            None if !self.files.is_released() => {
                game.open_stream(loc.stream)
                    .ok()?
                    .layout()
                    .resources
                    .get(loc.resource)?
                    .header
            }
            None => return None,
        };
        Some(ResourceKey::new(
            &game.streams()[loc.stream].stream_name(),
            &header,
        ))
    }

    pub(super) fn workspace_mut(&mut self) -> Result<&mut Workspace, String> {
        // A task has it: what is here is a copy to show.
        if self.tasks.lent {
            return Err(tr("tasks.has_workspace").to_owned());
        }
        if self.workspace.is_none() {
            self.workspace = Some(self.workspace_for_reading()?);
        }
        let ws = self.workspace.as_mut().expect("just created");
        if self.ws_lock.is_none() {
            let lock = WorkspaceLock::acquire(ws.dir(), LOCK_HOLDER).map_err(|e| e.to_string())?;
            // Another program may have written it while the editor had no lock.
            ws.reload().map_err(|e| e.to_string())?;
            self.ws_lock = Some(lock);
        }
        Ok(ws)
    }

    /// Records what a view of resource `loc` asked for.
    pub(super) fn view_action(&mut self, loc: Location, action: ViewAction) {
        match action {
            ViewAction::SaveData { data, label } => self.save_resource(loc, data, &label),
            ViewAction::SaveScript { text, label } => self.save_script(loc, text, label),
            ViewAction::SaveStrings(table) => self.save_string_table(loc, &table),
            ViewAction::AddString {
                name,
                text,
                everywhere,
                translations,
            } => {
                if everywhere && !translations.is_empty() {
                    let translations = translations.into_iter().collect();
                    self.add_string_translated(&name, &text, &translations);
                } else {
                    self.add_string(loc, name, text, everywhere);
                }
            }
            ViewAction::EditStrings(edits) => {
                self.edit_strings_everywhere(&edits);
            }
            ViewAction::ImportTexture { pair, path } => {
                self.import_texture(loc.stream, pair, &path)
            }
            ViewAction::OpenLogicGraph { object } => {
                let Some(game) = &self.game else { return };
                let scope = format!(
                    "group:{}#{}",
                    game.streams()[loc.stream].stream_name(),
                    loc.resource
                );
                let group = doctor_toolkit::level::Location {
                    stream: loc.stream,
                    resource: loc.resource,
                };
                self.open_logic_tab(&scope, object.map(|o| (group, o)));
            }
            ViewAction::Apply { label, run } => self.apply_view_edit(&label, run),
            ViewAction::Open { stream, resource } => {
                self.open_location(Location { stream, resource })
            }
            ViewAction::OpenExternal { format } => self.open_external(loc, format),
            ViewAction::OpenInTab(mode) => {
                let id = self.open_resource_tab(loc);
                if let (Some(mode), Some(doc)) = (mode, self.docs.get_mut(&id)) {
                    for (_, view) in &mut doc.views {
                        view.set_mode(mode);
                    }
                }
            }
            ViewAction::Unlink(key) => self.unlink_external(&key),
            ViewAction::OpenInLevel => self.cine_open = Some(loc),
            ViewAction::ImportSound { number } => {
                if let Some(key) = self.key_of(loc) {
                    let target = format!("{key}#{number}");
                    self.open_sound_import(super::sound_tools::Target::Sound(target));
                }
            }
            ViewAction::OpenSound { page, mix } => self.open_sound_page(page, mix),
            ViewAction::LineTimes(name) => {
                self.open_line_times(super::line_times::Kind::Dialogue, name);
            }
            ViewAction::RecordVoice(request) => self.record_voice(request),
            ViewAction::StartWizard(task) => {
                if let Some(kind) = super::wizard::Kind::from_slug(task) {
                    let start = super::wizard::Start {
                        loc: Some(loc),
                        model: None,
                    };
                    self.start_wizard(kind, start);
                }
            }
        }
    }

    /// Records the text of a script with its bytecode.
    fn save_script(&mut self, loc: Location, text: String, label: String) {
        let name = label.clone();
        let run: crate::views::WorkspaceEdit = Box::new(move |game, ws| {
            let target =
                doctor_toolkit::import::file::FileTarget::game(game, loc.stream, loc.resource)?;
            doctor_toolkit::script::source::save(game, ws, &target, text.as_bytes(), &name)
                .map(|_| ())
        });
        self.apply_view_edit(&label, run);
    }

    /// Runs an edit a view prepared on the workspace.
    fn apply_view_edit(&mut self, label: &str, run: crate::views::WorkspaceEdit) {
        let Some(game) = self.game.clone() else {
            return;
        };
        // The label the edit recorded when it recorded one: it can say more
        // than the view knew (the copies of a material it changed).
        let result = self.workspace_mut().and_then(|ws| {
            let head = ws.head();
            run(&game, ws).map_err(|e| e.to_string())?;
            Ok((ws.head() != head)
                .then(|| ws.undo_label().map(str::to_owned))
                .flatten())
        });
        match result {
            Ok(recorded) => {
                let label = recorded.as_deref().unwrap_or(label);
                self.status = trf("edits.recorded", &[("label", &label)]);
            }
            Err(error) => self.notify(
                Level::Error,
                trf(
                    "edits.cannot_record",
                    &[("what", &label), ("error", &error)],
                ),
            ),
        }
        self.after_edit(None);
    }

    /// Records a texture imported from an image file.
    pub(super) fn import_texture(&mut self, stream: usize, pair: TexturePair, path: &Path) {
        let Some(game) = self.game.clone() else {
            return;
        };
        if let Some(dir) = path.parent() {
            self.settings.export_dirs.import = Some(dir.to_owned());
        }
        let is_png = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("png"));
        let result = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                self.workspace_mut()?
                    .import_texture(&game, stream, pair, &bytes, is_png)
                    .map_err(|e| e.to_string())
            });
        match result {
            Ok(texture) => {
                self.status = trf(
                    "edits.recorded_import",
                    &[
                        ("name", &texture.header.name),
                        ("width", &texture.header.width),
                        ("height", &texture.header.height),
                    ],
                );
            }
            Err(error) => self.notify(
                Level::Error,
                trf("edits.cannot_import", &[("error", &error)]),
            ),
        }
        self.after_edit(Some(stream));
    }

    /// Records new data for a resource (SimGroup and other logic edits, apx
    /// imports); the views keep their selection.
    pub(super) fn save_resource(&mut self, loc: Location, data: Vec<u8>, label: &str) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let index = self.index.clone();
        let result = self.workspace_mut().and_then(|ws| {
            if let Some(index) = &index {
                let problems = doctor_toolkit::level::compat::check_resource_data(
                    &game,
                    index,
                    Some(ws),
                    (loc.stream, loc.resource),
                    &data,
                )
                .map_err(|e| e.to_string())?;
                if let Some(problem) = problems.into_iter().next() {
                    return Err(problem);
                }
            }
            ws.set_resource(&game, loc.stream, loc.resource, data, label)
                .map_err(|e| e.to_string())
        });
        match result {
            Ok(true) => self.status = trf("edits.recorded", &[("label", &label)]),
            Ok(false) => self.status = tr("edits.no_change_data").to_owned(),
            Err(error) => self.notify(
                Level::Error,
                trf("edits.cannot_record_edit", &[("error", &error)]),
            ),
        }
        self.after_edit(Some(loc.stream));
    }

    /// Records an edited string table.
    pub(super) fn save_string_table(&mut self, loc: Location, table: &StringTable) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let result = self.workspace_mut().and_then(|ws| {
            ws.set_string_table(&game, loc.stream, loc.resource, table)
                .map_err(|e| e.to_string())
        });
        match result {
            Ok(true) => self.status = tr("edits.recorded_strings").to_owned(),
            Ok(false) => self.status = tr("edits.no_change_strings").to_owned(),
            Err(error) => self.notify(
                Level::Error,
                trf("edits.cannot_save_strings", &[("error", &error)]),
            ),
        }
        self.after_edit(Some(loc.stream));
    }

    /// Records a new version of a game file outside the streams (a movie).
    pub(super) fn record_file(
        &mut self,
        key: doctor_toolkit::workspace::FileKey,
        data: Vec<u8>,
        label: &str,
    ) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let result = self.workspace_mut().and_then(|ws| {
            ws.set_file(&game, &key, data, label)
                .map_err(|e| e.to_string())
        });
        match result {
            Ok(_) => self.status = trf("edits.recorded", &[("label", &label)]),
            Err(error) => self.notify(
                Level::Error,
                trf("edits.cannot_record", &[("what", &key), ("error", &error)]),
            ),
        }
        self.after_edit(None);
    }

    /// Removes changes of files outside the streams from the workspace.
    fn revert_files(&mut self, keys: &[doctor_toolkit::workspace::FileKey]) {
        let label = trn("edits.revert_files", keys.len() as u64, &[]);
        match self.change_history(|ws| ws.revert_files(keys, &label)) {
            Ok(true) => self.status = trf("edits.in_workspace", &[("label", &label)]),
            Ok(false) => self.status = tr("edits.nothing_to_revert").to_owned(),
            Err(error) => self.notify(
                Level::Error,
                trf("edits.cannot_revert", &[("error", &error)]),
            ),
        }
        self.after_edit(None);
    }

    /// Adds a string to string table `loc`, or to the tables of every language.
    pub(super) fn add_string(
        &mut self,
        loc: Location,
        name: String,
        text: String,
        everywhere: bool,
    ) {
        use doctor_toolkit::text::{self, NewString, TableRef};
        let Some(game) = self.game.clone() else {
            return;
        };
        let index = match &self.index {
            Some(index) => index.clone(),
            None => std::sync::Arc::new(game.build_index(|_| {}).0),
        };
        let new = NewString {
            name,
            text,
            ..Default::default()
        };
        let result = self.workspace_mut().and_then(|ws| {
            let tables = if everywhere {
                text::language_tables(&game, &index).map_err(|e| e.to_string())?
            } else {
                vec![TableRef {
                    stream: loc.stream,
                    resource: loc.resource,
                    language: None,
                }]
            };
            let plan =
                text::plan_add(&game, ws, &index, &tables, &new).map_err(|e| e.to_string())?;
            plan.commit(ws, &game).map_err(|e| e.to_string())?;
            Ok(plan)
        });
        match result {
            Ok(plan) => {
                self.status = trf(
                    "edits.string_added",
                    &[
                        ("label", &plan.label),
                        ("name", &plan.added.name),
                        ("hash", &format_args!("{:08x}", plan.added.hash)),
                    ],
                )
            }
            Err(error) => self.notify(
                Level::Error,
                trf("edits.cannot_add_string", &[("error", &error)]),
            ),
        }
        self.after_edit(None);
    }

    /// After an edit of the workspace, also one that failed: refreshes the
    /// marks and the views of `stream` (of all streams for `None`). In direct
    /// mode the edit is then written into the game — when there is one: after
    /// a failed import, edits made earlier are not written in its place.
    pub(super) fn after_edit(&mut self, stream: Option<usize>) {
        let recorded = self.history_place() != self.ops_seen;
        self.refresh_views(stream);
        if self.direct && recorded {
            self.apply(false);
        }
        self.reload_cine();
    }

    fn refresh_views(&mut self, stream: Option<usize>) {
        self.refresh_status();
        self.reload_docs(stream);
        for level in self.levels.values_mut() {
            level.refresh(self.workspace.as_ref(), None);
        }
        for logic in self.logics.values_mut() {
            logic.refresh();
        }
    }

    pub(super) fn apply(&mut self, force: bool) {
        self.apply_then(force, |_, _| {});
    }

    /// [`Self::apply`], then `then` with whether the game has every edit.
    pub(super) fn apply_then(
        &mut self,
        force: bool,
        then: impl FnOnce(&mut Self, bool) + Send + 'static,
    ) {
        if self.game.is_none() {
            return;
        }
        if self.workspace.is_none() || self.project_refuses_write() || self.refuse_write() {
            // Direct mode comes here after an edit: it is recorded, and the
            // editor shows it.
            if self.history_place() != self.ops_seen {
                self.refresh_views(None);
            }
            return;
        }
        if self.direct && self.job.is_some() {
            // An edit recorded while a check runs: written after it.
            self.tasks.apply_later = true;
            return;
        }
        let options = ApplyOptions {
            force,
            streams: None,
        };
        self.run_on_workspace(
            tr("tasks.apply").to_owned(),
            Touches::Game,
            move |game, ws| ws.apply(game, options),
            move |app, ended| {
                app.tell_applied(ended);
                let whole = (app.ws_status.as_ref())
                    .is_some_and(|s| s.is_up_to_date() && s.conflicts().is_empty());
                then(app, whole);
            },
        );
    }

    fn tell_applied(&mut self, ended: Ended<doctor_toolkit::workspace::ApplyReport>) {
        let (level, message) = match ended {
            Ended::Cancelled => return,
            Ended::Done(report) if report.streams.is_empty() => {
                (Level::Info, tr("edits.up_to_date").to_owned())
            }
            Ended::Done(report) => {
                let mut text = trf(
                    "edits.applied",
                    &[
                        (
                            "streams",
                            &trn("count.streams", report.streams.len() as u64, &[]),
                        ),
                        (
                            "files",
                            &trn("count.files", report.written.len() as u64, &[]),
                        ),
                    ],
                );
                let mut level = Level::Info;
                if let Some(warning) = report.warnings.first() {
                    text += &trf("edits.applied_warning", &[("warning", warning)]);
                    level = Level::Warning;
                }
                (level, text)
            }
            Ended::Failed(error) => (
                Level::Error,
                trf("edits.cannot_apply", &[("error", &error)]),
            ),
        };
        self.notify(level, message);
    }

    pub(super) fn unapply(&mut self) {
        if self.workspace.is_none() || self.refuse_write() {
            return;
        }
        self.run_on_workspace(
            tr("tasks.unapply").to_owned(),
            Touches::Game,
            |game, ws| ws.unapply(game, false),
            |app, ended| {
                let (level, message) = match ended {
                    Ended::Cancelled => return,
                    Ended::Done(report) => (
                        Level::Info,
                        trn("edits.unapplied", report.streams.len() as u64, &[]),
                    ),
                    Ended::Failed(error) => (
                        Level::Error,
                        trf("edits.cannot_unapply", &[("error", &error)]),
                    ),
                };
                app.notify(level, message);
            },
        );
    }

    /// Puts back everything the toolkit wrote into the game. `changed`: what
    /// to do with the files another program changed since.
    pub(super) fn restore_originals(&mut self, changed: Changed) {
        let Some(game) = self.game.clone() else {
            return;
        };
        if self.refuse_write() {
            return;
        }
        self.run_task(
            tr("tasks.restore").to_owned(),
            Touches::Game,
            move || restore::everything(&game, changed),
            |app, ended| match ended {
                Ended::Cancelled => {}
                Ended::Done(done) => {
                    let level = match done.is_whole() {
                        true => Level::Info,
                        false => Level::Warning,
                    };
                    app.notify(level, doctor_toolkit_mods::restored::text(&done));
                    app.windows.changed_files = done.files.changed;
                }
                Ended::Failed(error) => app.notify(
                    Level::Error,
                    trf("edits.cannot_restore", &[("error", &error)]),
                ),
            },
        );
    }

    /// Runs a step on the history of the workspace. Like every write it
    /// needs the lock of the workspace: another program may be writing it.
    pub(super) fn change_history<T>(
        &mut self,
        step: impl FnOnce(&mut Workspace) -> doctor_toolkit::Result<T>,
    ) -> Result<T, String> {
        // The first write takes the lock and reloads. A history position (or
        // even "last operation") may now refer to another writer's work.
        let shown = self.workspace.as_ref().map(|ws| ws.manifest().revision);
        let ws = self.workspace_mut()?;
        if shown.is_some_and(|revision| revision != ws.manifest().revision) {
            // Refresh first, so after_edit cannot apply someone else's edits
            // to the game in direct mode.
            self.refresh_views(None);
            self.reload_cine();
            self.check_stale();
            return Err(tr("history.reloaded").to_owned());
        }
        step(ws).map_err(|e| e.to_string())
    }

    pub(super) fn undo(&mut self) {
        if self.workspace.is_none() {
            self.status = tr("edits.nothing_to_undo").to_owned();
            return;
        }
        match self.change_history(Workspace::undo) {
            Ok(Some(label)) => self.status = trf("edits.undone", &[("label", &label)]),
            Ok(None) => self.status = tr("edits.nothing_to_undo").to_owned(),
            Err(error) => {
                self.notify(Level::Error, trf("edits.cannot_undo", &[("error", &error)]));
            }
        }
        self.after_edit(None);
        // An undone rebase leaves its edits stale again.
        self.check_stale();
    }

    pub(super) fn redo(&mut self) {
        if self.workspace.is_none() {
            self.status = tr("edits.nothing_to_redo").to_owned();
            return;
        }
        match self.change_history(Workspace::redo) {
            Ok(Some(label)) => self.status = trf("edits.redone", &[("label", &label)]),
            Ok(None) => self.status = tr("edits.nothing_to_redo").to_owned(),
            Err(error) => {
                self.notify(Level::Error, trf("edits.cannot_redo", &[("error", &error)]));
            }
        }
        self.after_edit(None);
        self.check_stale();
    }

    fn revert(&mut self, keys: &[ResourceKey]) {
        let label = if keys.len() == 1 {
            trf("edits.revert_one", &[("key", &keys[0])])
        } else {
            trn("edits.revert_changes", keys.len() as u64, &[])
        };
        self.reverted(&label, |ws| ws.revert(keys, &label));
    }

    /// Records that a resource is taken out of the game, and says what still
    /// names it (when the index of the game is there).
    pub(super) fn remove_from_game(&mut self, key: &ResourceKey) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let label = trf("edits.remove_one", &[("key", key)]);
        let keys = std::slice::from_ref(key);
        let done = self.workspace_mut().and_then(|ws| {
            ws.remove_resources(&game, &label, keys)
                .map_err(|e| e.to_string())
        });
        match done {
            Ok(Some(_)) => self.status = trf("edits.in_workspace", &[("label", &label)]),
            Ok(None) => self.status = tr("edits.removed_already").to_owned(),
            Err(error) => {
                self.notify(
                    Level::Error,
                    trf("edits.cannot_remove", &[("error", &error)]),
                );
                return;
            }
        }
        if let Some(index) = self.nav.index.clone() {
            for user in doctor_toolkit::workspace::remove::users(&index, keys) {
                let few: Vec<String> = user.users.iter().take(3).map(|k| k.to_string()).collect();
                let count = trn("count.resources", user.count as u64, &[]);
                self.notify(
                    Level::Warning,
                    trf(
                        "edits.still_named",
                        &[("key", key), ("count", &count), ("users", &few.join(", "))],
                    ),
                );
            }
        }
        self.after_edit(None);
    }

    /// Takes every change out of the workspace — of resources, of files
    /// outside the streams, and the streams it creates — as one operation.
    pub(super) fn revert_all(&mut self) {
        let label = tr("changes.discard_all").to_owned();
        self.reverted(&label, |ws| {
            let since = ws.head();
            let changed = ws.revert_all()?;
            ws.squash(since, &label)?;
            Ok(changed)
        });
    }

    fn reverted(
        &mut self,
        label: &str,
        step: impl FnOnce(&mut Workspace) -> doctor_toolkit::Result<bool>,
    ) {
        if self.workspace.is_none() {
            return;
        }
        match self.change_history(step) {
            Ok(true) => self.status = trf("edits.in_workspace", &[("label", &label)]),
            Ok(false) => self.status = tr("edits.nothing_to_revert").to_owned(),
            Err(error) => self.notify(
                Level::Error,
                trf("edits.cannot_revert", &[("error", &error)]),
            ),
        }
        self.after_edit(None);
    }

    /// Reuse an existing editor (including its draft) when navigating by key.
    pub(super) fn open_workspace_tab(&mut self, key: &ResourceKey) {
        if let Some(loc) = self.locate_key(&key.to_string()) {
            self.open_resource_tab(loc);
        } else {
            self.notify(Level::Warning, trf("project.no_asset", &[("key", key)]));
        }
    }

    /// Shows a resource by key in its stream.
    pub(super) fn open_key(&mut self, key: &ResourceKey) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let Some(stream) = game.find_stream(&key.stream) else {
            self.notify(
                Level::Warning,
                trf("edits.stream_missing", &[("stream", &key.stream)]),
            );
            return;
        };
        let index = self
            .files
            .get(&game, stream)
            .ok()
            .and_then(|file| key.find_in(file.layout()));
        match index {
            Some(resource) => self.open_location(Location { stream, resource }),
            None => self.open_file(FileSel::Stream(stream), false),
        }
    }

    /// The change indicator of the toolbar (direct mode is in the menu of
    /// "Apply to game", stage 52).
    pub(super) fn workspace_bar(&mut self, ui: &mut egui::Ui, texts: bool) {
        let unsaved = self.unsaved_documents();
        let (text, color) = self.workspace_bar_text();
        let mut label = RichText::new(text);
        if let Some(color) = color {
            label = label.color(super::theme::status_color(ui, color));
        }
        if ui
            .button(label)
            .on_hover_text(tr("edits.bar_hint"))
            .clicked()
        {
            self.show_comparison();
        }
        let warning = super::theme::status_color(ui, PENDING);
        if !unsaved.is_empty() {
            let titles: Vec<&str> = unsaved.iter().map(|u| u.title.as_str()).collect();
            ui.label(
                RichText::new(if texts {
                    tr("edits.unsaved").to_owned()
                } else {
                    trf("ux.drafts", &[("n", &unsaved.len())])
                })
                .color(warning),
            )
            .on_hover_text(format!(
                "{}\n{}",
                tr("edits.unsaved_hint"),
                titles.join("\n")
            ));
        }
        if self.direct
            && ui
                .button(RichText::new(tr("ux.immediate")).strong().color(warning))
                .on_hover_text(tr("ux.stop_direct"))
                .clicked()
        {
            self.direct = false;
        }
    }

    /// The text of the button of the Changes panel and its color.
    pub(super) fn workspace_bar_text(&self) -> (String, Option<egui::Color32>) {
        if !self.base.stale.is_empty() {
            return (tr("ux.stale_compare").into(), Some(CONFLICT));
        }
        if self.has_project_workspace() {
            let n = self.workspace.as_ref().map_or(0, Workspace::len);
            return (trf("ux.project_n", &[("n", &n)]), None);
        }
        match &self.ws_status {
            Some(s) if !s.conflicts().is_empty() => (
                trf(
                    "edits.bar_conflict",
                    &[("count", &s.count(ChangeState::Conflict))],
                ),
                Some(CONFLICT),
            ),
            Some(s) if !s.is_up_to_date() => (
                trf(
                    "edits.bar_pending",
                    &[(
                        "count",
                        &(s.count(ChangeState::Pending)
                            + s.pending_reverts.len()
                            + s.pending_file_reverts.len()),
                    )],
                ),
                Some(PENDING),
            ),
            Some(s) if !s.changes.is_empty() => (
                trf(
                    "edits.bar_applied",
                    &[("count", &(s.changes.len() + s.files.len()))],
                ),
                Some(APPLIED),
            ),
            _ => (tr("pane.changes").to_owned(), None),
        }
    }

    /// The Changes panel and what it asks for.
    pub(super) fn changes_pane(&mut self, ui: &mut egui::Ui) {
        // What the game changed under a stale edit is compared when the
        // panel shows that edit, not every frame.
        let game = self.disk_game();
        let own = self.own_mod_id();
        let workspace = self.workspace.as_ref();
        let base_detail = |key: &ResourceKey| {
            let (Some(game), Some(ws)) = (&game, workspace) else {
                return Err(tr("edits.no_game").to_owned());
            };
            let given = super::document::given_of(game, ws, own.as_deref())?;
            ws.base_detail(game, &given, key).map_err(|e| e.to_string())
        };
        let stale = crate::changes_view::StaleChanges {
            project: self.has_project_workspace(),
            stale: &self.base.stale,
            detail: &base_detail,
        };
        let action = self
            .changes
            .ui(ui, workspace, self.ws_status.as_ref(), &stale);
        use super::document::Rebase;
        match action {
            Some(ChangesAction::Rebase(None)) => self.rebase(Rebase::All),
            Some(ChangesAction::Rebase(Some(keys))) => self.rebase(Rebase::Merge(keys)),
            Some(ChangesAction::KeepMine(keys)) => self.rebase(Rebase::KeepMine(keys)),
            Some(ChangesAction::TakeBase(keys)) => self.rebase(Rebase::TakeBase(keys)),
            Some(ChangesAction::Undo) => self.undo(),
            Some(ChangesAction::Redo) => self.redo(),
            // Overwriting foreign changes was confirmed in the panel.
            Some(ChangesAction::Apply(true)) => {
                self.review_write(super::write_review::Write::Apply { force: true })
            }
            Some(ChangesAction::Package) if self.offline() => self.show_active_database(),
            Some(ChangesAction::Package) => self.pending.push(super::Command::WizardPackage),
            Some(ChangesAction::Apply(false)) => self.apply_checked(),
            Some(ChangesAction::Unapply) => self.unapply(),
            Some(ChangesAction::Revert(keys)) => self.revert(&keys),
            Some(ChangesAction::RevertFiles(keys)) => self.revert_files(&keys),
            Some(ChangesAction::RevertAll) => self.revert_all(),
            Some(ChangesAction::Open(key)) => self.open_key(&key),
            None => {}
        }
    }
}
