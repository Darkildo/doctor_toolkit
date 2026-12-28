//! Game-logic projects use the same project browser and document lifetime as
//! other sources. Keep only the active document's search index in memory.

mod review;

use super::*;
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::project::{
    NewDocument,
    logic::{self, Hit, SearchIndex},
};
use std::sync::mpsc::{Receiver, TryRecvError};

const LIMIT: usize = 500;

type Indexed = (Arc<Project>, SearchIndex);
type Update = Receiver<Result<doctor_toolkit::Result<Indexed>, String>>;

pub(super) struct Search {
    root: PathBuf,
    index: Arc<SearchIndex>,
    project: Arc<Project>,
    names: Option<Arc<doctor_toolkit::navigation::GameIndex>>,
    watch: Option<logic::SourceWatch>,
    updating: Option<Update>,
    refresh_error: Option<String>,
    preview: Option<review::Preview>,
    query: String,
    searched: String,
    pending: Option<Receiver<Result<Vec<Hit>, String>>>,
    hits: Vec<Hit>,
    selected: usize,
    // Returning from a hit should not rebuild a watched project. Only
    // keep the index of the active project, and drop it on explicit close.
    hidden: bool,
    resume: Option<(String, String)>,
    error: Option<String>,
    focus: bool,
}

enum Action {
    Review,
    Build(Arc<logic::Review>, bool),
    Back,
    Dependencies(ResourceKey),
    Open,
    Graph,
    Entry,
    External,
    Refresh,
}

impl Search {
    fn selection(&self) -> Option<(String, String)> {
        self.hits
            .get(self.selected)
            .map(|hit| (self.searched.clone(), hit.file.clone()))
            .or_else(|| self.resume.clone())
    }

    fn poll_files(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.updating {
            let result = match rx.try_recv() {
                Ok(result) => result.and_then(|r| r.map_err(|e| e.to_string())),
                Err(TryRecvError::Disconnected) => Err(tr("ux.unavailable").to_owned()),
                Err(TryRecvError::Empty) => return,
            };
            self.updating = None;
            self.resume = self.selection();
            self.pending = None;
            self.hits.clear();
            self.selected = 0;
            self.searched.clear();
            match result {
                Ok((project, index)) => {
                    self.project = project;
                    self.index = Arc::new(index);
                    self.refresh_error = None;
                }
                Err(error) => self.refresh_error = Some(error),
            }
        }
        let Some(watch) = self.watch.as_ref() else {
            return;
        };
        if let Some(wait) = watch.remaining() {
            self.preview = None;
            if !wait.is_zero() {
                ctx.request_repaint_after(wait);
                return;
            }
        }
        if let Some(mut changes) = watch.take() {
            changes.reload |= self.refresh_error.is_some();
            let project = self.project.clone();
            let index = self.index.clone();
            let names = self.names.clone();
            self.updating = Some(crate::jobs::background(ctx, move || {
                let project = if changes.reload {
                    Arc::new(Project::open(project.root())?)
                } else {
                    project
                };
                let updated = index.refresh(&project, names.as_deref(), &changes)?;
                Ok((project, updated))
            }));
        }
    }

    // At most one scan per open window. Typing during a long scan supersedes
    // that result and schedules only the most recent text.
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err(tr("ux.unavailable").to_owned()),
                Err(TryRecvError::Empty) => return,
            };
            self.pending = None;
            if self.searched == self.query {
                match result {
                    Ok(hits) => {
                        if let Some((query, file)) = self.resume.take()
                            && query == self.searched
                            && let Some(i) = hits.iter().position(|hit| hit.file == file)
                        {
                            self.selected = i;
                        }
                        self.hits = hits;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
        }
        if self.searched != self.query {
            self.hits.clear();
            self.selected = 0;
            self.error = None;
            self.searched.clone_from(&self.query);
            if !self.query.trim().is_empty() {
                let index = self.index.clone();
                let query = self.query.clone();
                self.pending = Some(crate::jobs::background(ctx, move || {
                    index.query(&query, LIMIT)
                }));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        self.poll_files(ui.ctx());
        if let Some(preview) = &mut self.preview {
            return preview.ui(ui);
        }
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("project.review")).clicked() {
                action = Some(Action::Review);
            }
            if ui.button(tr("project.refresh")).clicked() {
                action = Some(Action::Refresh);
            }
            if self.updating.is_some() {
                ui.spinner();
            }
            ui.weak(tr(if self.watch.is_some() {
                "project.search_hint"
            } else {
                "project.search_manual"
            }));
        });
        let response = ui.add(
            doctor_toolkit_mods::theme::line_edit(&mut self.query)
                .desired_width(f32::INFINITY)
                .hint_text(tr("project.search_box")),
        );
        if std::mem::take(&mut self.focus) {
            response.request_focus();
        }
        if let Some(error) = &self.refresh_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return action;
        }
        self.poll(ui.ctx());
        if self.pending.is_some() {
            ui.spinner();
            return action;
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return action;
        }
        if self.index.is_empty() {
            ui.weak(tr("project.search_empty"));
            return action;
        }
        let count = if self.hits.len() == LIMIT {
            format!("{LIMIT}+")
        } else {
            self.hits.len().to_string()
        };
        ui.weak(trf(
            "project.search_count",
            &[("hits", &count), ("files", &self.index.len())],
        ));
        for (file, why) in self.index.unread().take(3) {
            ui.colored_label(ui.visuals().warn_fg_color, format!("{file}: {why}"));
        }
        if let Some(hit) = self.hits.get(self.selected) {
            let path = if hit.line == 0 {
                hit.file.clone()
            } else {
                format!("{} · {}", hit.file, hit.line)
            };
            ui.add(egui::Label::new(&path).truncate())
                .on_hover_text(&path);
            ui.horizontal_wrapped(|ui| {
                for (title, cmd) in [
                    ("unique.open", Action::Open),
                    ("unique.graph", Action::Graph),
                    ("project.show_entry", Action::Entry),
                    ("project.external", Action::External),
                ] {
                    if ui.button(tr(title)).clicked() {
                        action = Some(cmd);
                    }
                }
            });
        }
        ui.separator();
        let scroll = egui::ScrollArea::vertical()
            .id_salt(("logic-hits", &self.searched))
            .auto_shrink([false, false]);
        let height = ui.text_style_height(&egui::TextStyle::Body) * 2. + 8.;
        scroll.show_rows(ui, height, self.hits.len(), |ui, range| {
            for at in range {
                let hit = &self.hits[at];
                let key = hit.key.to_string();
                // Truncating a multiline button hides the actual match. Clip the
                // two lines independently and preserve the fixed virtual row height.
                let selected = self.selected == at;
                let title = format!("{} · {key}", hit.name);
                let detail = if hit.line == 0 {
                    hit.file.clone()
                } else {
                    hit.snippet.trim().replace(['\r', '\n'], " ")
                };
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), height),
                    egui::Sense::click(),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::Button,
                        ui.is_enabled(),
                        selected,
                        format!("{title}\n{detail}"),
                    )
                });
                let visuals = ui.style().interact_selectable(&response, selected);
                if selected || response.hovered() || response.has_focus() {
                    ui.painter()
                        .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
                }
                let font = egui::TextStyle::Body.resolve(ui.style());
                let painter = ui.painter().with_clip_rect(rect.shrink(2.));
                let pos = rect.left_top() + egui::vec2(6., 4.);
                painter.text(
                    pos,
                    egui::Align2::LEFT_TOP,
                    title,
                    font.clone(),
                    visuals.text_color(),
                );
                painter.text(
                    pos + egui::vec2(0., ui.text_style_height(&egui::TextStyle::Body)),
                    egui::Align2::LEFT_TOP,
                    &detail,
                    font,
                    if selected {
                        visuals.text_color()
                    } else {
                        ui.visuals().weak_text_color()
                    },
                );
                let response = response.on_hover_text(format!("{}\n{key}\n{detail}", hit.file));
                if response.clicked() {
                    self.selected = at;
                    if response.double_clicked() {
                        action = Some(Action::Open);
                    }
                }
            }
        });
        action
    }
}

impl BrowserApp {
    pub(in crate::app) fn logic_project_dialog(&mut self) {
        let Some(game) = self.base_game() else {
            return;
        };
        if let Some(dir) = rfd::FileDialog::new()
            .set_title(tr("project.logic_destination"))
            .pick_folder()
        {
            self.create_logic_project(game, dir);
        }
    }

    pub(in crate::app) fn create_logic_project(&mut self, game: Arc<GameInstance>, dir: PathBuf) {
        // The database inspector can show an independent snapshot, even at
        // a path previously occupied by a different version. The navigation
        // index follows the active editor, so only use it for that source.
        let index = self.nav.index.clone().filter(|idx| {
            self.game.as_ref().is_some_and(|active| {
                Arc::ptr_eq(active, &game)
                    && !active.has_staged()
                    && idx.root() == game.root()
                    && idx.stream_count() == game.streams().len()
            })
        });
        let target = dir.clone();
        let doc = NewDocument {
            name: dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        };
        self.run_task(
            tr("cmd.project_logic").into(),
            Touches::Nothing,
            move || {
                if game.is_database() {
                    crate::app::asset_database::checked_snapshot(&game)?;
                }
                logic::create(&game, &target, &doc, index.as_deref()).map(|(_, report)| report)
            },
            move |app, end| match end {
                Ended::Done(report) => {
                    app.notify(
                        Level::Info,
                        trf(
                            "project.created",
                            &[
                                ("path", &dir.display()),
                                ("files", &report.files),
                                ("resources", &report.resources),
                            ],
                        ),
                    );
                    for note in report.notes.iter().take(6) {
                        app.notes.push(Level::Warning, note);
                    }
                    app.asset_database.open = false;
                    app.open_project_tab();
                    app.open_document(dir, &app.ctx.clone());
                }
                Ended::Failed(err) => app.notify(Level::Error, err),
                Ended::Cancelled => {}
            },
        );
    }

    pub(in crate::app) fn open_logic_search(&mut self) {
        let Some(document) = &self.document else {
            return;
        };
        let root = document.root.clone();
        if !self.project_shows(&root) {
            self.project_follow();
        }
        if let Some(search) = self.project.search.as_mut()
            && search.root == root
            && search.hidden
            && search.watch.is_some()
            && search.refresh_error.is_none()
        {
            search.hidden = false;
            search.focus = true;
            return;
        }
        let path = root.clone();
        let labels = self.nav.index.clone();
        let names = labels.clone();
        let ctx = self.ctx.clone();
        self.run_task(
            tr("project.search_index").into(),
            Touches::Nothing,
            move || {
                let watch =
                    logic::SourceWatch::new(&path, move |after| ctx.request_repaint_after(after))
                        .ok();
                let project = Arc::new(Project::open(path)?);
                let index = SearchIndex::available(&project, labels.as_deref())?;
                Ok((watch, project, index))
            },
            move |app, end| match end {
                Ended::Done((watch, project, index))
                    if app.project_shows(&root)
                        && app.document.as_ref().is_some_and(|d| d.root == root) =>
                {
                    let previous = app.project.search.take();
                    let resume = previous.as_ref().and_then(Search::selection);
                    let query = previous.map(|search| search.query).unwrap_or_default();
                    app.project.search = Some(Search {
                        root,
                        index: Arc::new(index),
                        project,
                        watch,
                        names,
                        updating: None,
                        refresh_error: None,
                        preview: None,
                        query,
                        searched: String::new(),
                        pending: None,
                        hits: Vec::new(),
                        selected: 0,
                        hidden: false,
                        resume,
                        error: None,
                        focus: true,
                    });
                }
                Ended::Failed(err) => app.notify(Level::Error, err),
                _ => {}
            },
        );
    }

    pub(in crate::app) fn logic_search_window(&mut self, ctx: &egui::Context) {
        let Some(mut search) = self.project.search.take() else {
            return;
        };
        if self.document.as_ref().is_none_or(|d| d.root != search.root) {
            return;
        }
        if search.hidden {
            // Poll for incremental changes but defer the query until return.
            search.poll_files(ctx);
            self.project.search = Some(search);
            return;
        }
        let mut open = true;
        let mut action = None;
        crate::app::theme::window(ctx, tr("cmd.logic_search"))
            .id(egui::Id::unique("logic-source-search"))
            .min_size([380., 280.])
            .default_size([760., 480.])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.job.is_none(), |ui| action = search.ui(ui));
            });
        if !open {
            return;
        }
        let action = match action {
            Some(Action::Back) => {
                search.preview = None;
                None
            }
            Some(Action::Refresh) => {
                self.project.search = Some(search);
                self.open_logic_search();
                return;
            }
            Some(Action::Review) => {
                self.preview_logic(search.root.clone());
                None
            }
            Some(Action::Build(review, zip)) => {
                self.project.search = Some(search);
                self.request_logic_build(review, zip);
                return;
            }
            Some(Action::Dependencies(key)) => {
                self.open_dependencies(key);
                None
            }
            other => other,
        };
        if let Some(action) = action
            && let Some(hit) = search.hits.get(search.selected)
        {
            match action {
                Action::Open => {
                    if let Some(loc) = self.locate_key(&hit.key.to_string()) {
                        self.open_resource_tab(loc);
                        search.hidden = true;
                    } else {
                        self.notify(
                            Level::Warning,
                            trf("project.no_asset", &[("key", &hit.key)]),
                        );
                    }
                }
                Action::Graph => {
                    self.open_dependencies(hit.key.clone());
                    search.hidden = true;
                }
                Action::Entry => {
                    self.project_reveal_entry(&hit.entry);
                    self.open_project_tab();
                    search.hidden = true;
                }
                Action::External => self.project_open_external(search.root.join(&hit.file)),
                _ => {}
            }
        }
        self.project.search = Some(search);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Command;
    use crate::app::shell_tests::{fixture, frame, seen};
    use doctor_toolkit::asset_db::Database;
    use doctor_toolkit::testing as mini;

    #[test]
    fn create_search_and_follow_logic_in_both_source_modes() {
        let mut f = fixture("logic-project-search");
        let game = f.app.base_game().unwrap();
        let db = Database::build(&game, &f.base.join("db")).unwrap();
        let snapshot = Arc::new(GameInstance::from_database(db));
        assert!(f.app.enabled(Command::ProjectLogic));
        assert!(!f.app.enabled(Command::LogicSearch));
        for source in [game, snapshot] {
            let root = f.base.join(if source.is_database() {
                "packed"
            } else {
                "native"
            });
            f.app.create_logic_project(source.clone(), root.clone());
            f.wait();
            assert_eq!(
                f.app.project_root().as_ref(),
                Some(&root),
                "{}",
                f.app.status
            );
            assert_eq!(f.app.offline(), source.is_database());
            let project = Project::open(&root).unwrap();
            assert!(
                !project
                    .entries()
                    .any(|(_, e, _)| matches!(e.kind, Kind::Texture))
            );
            assert!(f.app.enabled(Command::LogicSearch));
            f.app.run(Command::LogicSearch, &f.ctx);
            f.wait();
            f.frame();
            let output = frame(&f.ctx, &mut f.app, vec![]);
            assert!(!seen(&output, tr("cmd.logic_search")).is_empty());
            let search = f.app.project.search.as_mut().unwrap();
            assert!(!search.index.is_empty());
            // Only the most recent request is allowed to populate the list.
            search.query = "absent".into();
            search.poll(&f.ctx);
            search.query = "Hello".into();
            let start = Instant::now();
            while search.hits.is_empty() {
                search.poll(&f.ctx);
                assert!(
                    start.elapsed() < Duration::from_secs(8),
                    "{:?}",
                    search.error
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            let hit = search
                .hits
                .iter()
                .find(|h| h.line > 0 && h.key.stream == mini::LEVEL)
                .unwrap()
                .clone();
            assert!(hit.snippet.contains("Hello"));
            let output = frame(&f.ctx, &mut f.app, vec![]);
            assert!(!seen(&output, &hit.snippet).is_empty());
            let at = f.app.locate_key(&hit.key.to_string()).unwrap();
            assert_eq!(at.stream, source.find_stream(mini::LEVEL).unwrap());
            f.app.open_dependencies(hit.key.clone());
            f.wait();
            assert!(f.app.unique_assets.is_some(), "{}", f.app.status);
            f.frame();
            f.app.close_document(&f.ctx);
            f.frame();
            assert!(f.app.project.search.is_none());
            assert!(f.app.unique_assets.is_none());
        }
    }
    #[test]
    fn returning_from_a_hit_reuses_the_watched_project_and_selection() {
        let mut f = fixture("logic-project-resume");
        let game = f.app.base_game().unwrap();
        f.app.create_logic_project(game, f.base.join("Logic"));
        f.wait();
        f.app.open_logic_search();
        f.wait();
        let search = f.app.project.search.as_mut().unwrap();
        let index = search.index.clone();
        let query = "Hello";
        search.query = query.into();
        search.searched = query.into();
        search.hits = index.query(query, LIMIT);
        search.selected = search.hits.len() - 1;
        let hit = search.hits[search.selected].clone();

        // Follow a real button in the search window.
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        let pos = seen(&output, tr("project.show_entry"))[0].center();
        for pressed in [true, false] {
            frame(
                &f.ctx,
                &mut f.app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(f.app.project.selected.as_ref(), Some(&hit.entry));
        assert!(f.app.project.search.as_ref().unwrap().hidden);
        f.app.open_logic_search();
        assert!(f.app.job.is_none());
        let search = f.app.project.search.as_ref().unwrap();
        assert!(Arc::ptr_eq(&index, &search.index));
        assert!(!search.hidden);
        assert_eq!(search.hits[search.selected].file, hit.file);

        // A manual refresh really rereads the project.
        f.app.open_logic_search();
        f.wait();
        let search = f.app.project.search.as_mut().unwrap();
        assert!(!Arc::ptr_eq(&index, &search.index));
        let start = Instant::now();
        while search.hits.is_empty() {
            search.poll(&f.ctx);
            assert!(start.elapsed() < Duration::from_secs(8));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(search.hits[search.selected].file, hit.file);
    }

    #[test]
    fn partial_logic_build_keeps_an_unselected_draft_and_exports_one_resource() {
        let mut f = fixture("logic-project-selection");
        let game = f.app.base_game().unwrap();
        let db = Database::build(&game, &f.base.join("db")).unwrap();
        let root = f.base.join("logic");
        f.app
            .create_logic_project(Arc::new(GameInstance::from_database(db)), root.clone());
        f.wait();
        let project = Project::open(&root).unwrap();
        for (stream, old, new) in [
            (mini::TEXT, "Yes", "excluded"),
            (mini::LEVEL, "Hello", "included"),
        ] {
            let id = project
                .entries()
                .find(|(_, entry, _)| {
                    entry.kind == Kind::Strings && entry.keys.iter().any(|k| k.stream == stream)
                })
                .unwrap()
                .0;
            let file = root.join(id);
            let text = std::fs::read_to_string(&file).unwrap();
            assert!(text.contains(old));
            std::fs::write(&file, text.replace(old, new)).unwrap();
        }
        f.app.open_logic_search();
        f.wait();
        let draft = f.type_in_tab("my draft");
        f.app.preview_logic(root.clone());
        f.wait();
        let search = f.app.project.search.as_mut().unwrap();
        let mut review = search.preview.as_ref().unwrap().review.clone();
        let excluded = review
            .entries()
            .iter()
            .position(|row| row.keys.iter().any(|k| k.stream == mini::TEXT))
            .unwrap();
        Arc::make_mut(&mut review).select(excluded, false);
        assert_eq!(review.included_count(), 1);
        let zip = f.base.join("Проверка 1.zip");
        f.app.leave(
            crate::app::unsaved::Leave::BuildLogic(review, Some(zip.clone())),
            &f.ctx,
        );
        assert!(!f.app.asks_about_unsaved());
        f.wait();
        assert!(f.unsaved(draft), "{}", f.app.status);
        assert_eq!(f.table(f.strings()).strings[0][0], "Yes");
        assert!(zip.is_file(), "{}", f.app.status);
        doctor_toolkit::mods::ModArchive::open(&zip)
            .unwrap()
            .verify()
            .unwrap();
    }

    #[test]
    fn external_replacement_reindexes_and_review_respects_unsaved_edits() {
        use crate::app::unsaved::Answer;
        let mut f = fixture("logic-project-review");
        let game = f.app.base_game().unwrap();
        let db = Database::build(&game, &f.base.join("db")).unwrap();
        let root = f.base.join("packed");
        f.app
            .create_logic_project(Arc::new(GameInstance::from_database(db)), root.clone());
        f.wait();
        let project = Project::open(&root).unwrap();
        let id = project
            .entries()
            .find(|(_, entry, _)| {
                entry.kind == Kind::Strings && entry.keys.iter().any(|k| k.stream == mini::TEXT)
            })
            .unwrap()
            .0;
        f.app.open_logic_search();
        f.wait();
        let path = root.join(&id);
        let old = std::fs::read_to_string(&path).unwrap();
        let search = f.app.project.search.as_mut().unwrap();
        assert!(search.watch.is_some());
        search.query = "exchanged-live".into();
        search.poll(&f.ctx);
        doctor_toolkit::atomic::write(&path, old.replace("Yes", "exchanged-live").as_bytes())
            .unwrap();
        let start = Instant::now();
        while search.hits.is_empty() {
            search.poll_files(&f.ctx);
            search.poll(&f.ctx);
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "{:?}",
                search.error
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(search.hits[0].file, id);
        let draft = f.type_in_tab("my draft");
        f.app.preview_logic(root.clone());
        f.wait();
        let review = f
            .app
            .project
            .search
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .unwrap()
            .review
            .clone();
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("project.review_apply")).is_empty());
        assert!(!seen(&output, tr("project.review_zip")).is_empty());
        f.app.request_logic_build(review.clone(), false);
        assert!(f.app.asks_about_unsaved());
        f.app.answer_unsaved(Answer::Cancel, &f.ctx);
        assert!(f.unsaved(draft));
        assert_eq!(f.table(f.strings()).strings[0][0], "Yes");
        f.app.request_logic_build(review, false);
        assert!(f.app.asks_about_unsaved());
        f.app.answer_unsaved(Answer::Discard, &f.ctx);
        f.wait();
        assert!(!f.unsaved(draft));
        assert_eq!(
            f.table(f.strings()).strings[0][0],
            "exchanged-live",
            "{}",
            f.app.status
        );
        assert!(f.app.offline());
        assert!(f.app.project.search.is_some());
        f.app.preview_logic(root);
        f.wait();
        assert!(f.app.project.search.as_ref().unwrap().preview.is_none());
        assert!(
            f.app.status.contains(tr("project.review_empty")),
            "{}",
            f.app.status
        );
    }
}
