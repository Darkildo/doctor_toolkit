//! Game-logic projects use the same project browser and document lifetime as
//! other sources. Keep only the active document's search index in memory.

use super::*;
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::project::{
    NewDocument,
    logic::{self, Hit, SearchIndex},
};
use std::sync::mpsc::{Receiver, TryRecvError};

const LIMIT: usize = 500;

pub(super) struct Search {
    root: PathBuf,
    index: Arc<SearchIndex>,
    query: String,
    searched: String,
    pending: Option<Receiver<Result<Vec<Hit>, String>>>,
    hits: Vec<Hit>,
    selected: usize,
    error: Option<String>,
    focus: bool,
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    Graph,
    Entry,
    External,
    Refresh,
}

impl Search {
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
                    Ok(hits) => self.hits = hits,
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
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("project.refresh")).clicked() {
                action = Some(Action::Refresh);
            }
            ui.weak(tr("project.search_hint"));
        });
        let response = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .desired_width(f32::INFINITY)
                .hint_text(tr("project.search_box")),
        );
        if std::mem::take(&mut self.focus) {
            response.request_focus();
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
        let path = root.clone();
        let names = self.nav.index.clone();
        self.run_task(
            tr("project.search_index").into(),
            Touches::Nothing,
            move || {
                let project = Project::open(path)?;
                SearchIndex::build(&project, names.as_deref())
            },
            move |app, end| match end {
                Ended::Done(index)
                    if app.project_shows(&root)
                        && app.document.as_ref().is_some_and(|d| d.root == root) =>
                {
                    let query = app
                        .project
                        .search
                        .take()
                        .map(|search| search.query)
                        .unwrap_or_default();
                    app.project.search = Some(Search {
                        root,
                        index: Arc::new(index),
                        query,
                        searched: String::new(),
                        pending: None,
                        hits: Vec::new(),
                        selected: 0,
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
        let mut open = true;
        let mut action = None;
        egui::Window::new(tr("cmd.logic_search"))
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
        if matches!(action, Some(Action::Refresh)) {
            self.project.search = Some(search);
            self.open_logic_search();
            return;
        }
        if let Some(action) = action
            && let Some(hit) = search.hits.get(search.selected)
        {
            match action {
                Action::Open => {
                    if let Some(loc) = self.locate_key(&hit.key.to_string()) {
                        self.open_resource_tab(loc);
                        return;
                    }
                    self.notify(
                        Level::Warning,
                        trf("project.no_asset", &[("key", &hit.key)]),
                    );
                }
                Action::Graph => {
                    self.open_dependencies(hit.key.clone());
                    return;
                }
                Action::Entry => {
                    self.project.selected = Some(hit.entry.clone());
                    self.project.filter = hit.entry.clone();
                    self.project.only_changed = false;
                    self.open_project_tab();
                    return;
                }
                Action::External => self.project_open_external(search.root.join(&hit.file)),
                Action::Refresh => {}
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
}
