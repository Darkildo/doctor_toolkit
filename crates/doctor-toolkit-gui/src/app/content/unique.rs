//! An alternative Content Browser view. The catalog belongs to exactly one
//! workspace. A separately inspected snapshot can never open its resource
//! numbers in another game, or write into the editor’s active project.
mod edit;
mod graph;
use edit::{Edit, Editor};
use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::asset_catalog::{Catalog, Links};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::navigation::GameIndex;
use doctor_toolkit::project::Project;
use doctor_toolkit::workspace::{ResourceKey, Workspace};
use doctor_toolkit::{Result, work};
use doctor_toolkit_mods::i18n::{tr, trf};

use super::super::asset_database::{checked_project, checked_snapshot};
use super::super::tasks::{Ended, Touches};
use super::super::{BrowserApp, Level, ROW_HEIGHT, human_size};
use crate::nav::Location;

#[derive(Clone)]
struct Source {
    game: Arc<GameInstance>,
    project: Option<Arc<Project>>,
    editor_dir: Option<PathBuf>,
}

impl Source {
    fn active(&self, app: &BrowserApp) -> bool {
        (self.editor_dir.is_none() && self.game.is_database())
            || (app
                .game
                .as_ref()
                .is_some_and(|g| Arc::ptr_eq(g, &self.game))
                && app.workspace_dir() == self.editor_dir)
    }

    fn workspace(&self) -> Result<Option<Workspace>> {
        if self.game.is_database() {
            if let Some(p) = &self.project {
                checked_project(&self.game, p)?
                    .workspace(&self.game)
                    .map(Some)
            } else {
                checked_snapshot(&self.game)?;
                self.editor_dir
                    .as_deref()
                    .map(|dir| Workspace::for_game(&self.game, Some(dir)))
                    .transpose()
            }
        } else {
            Workspace::for_game(&self.game, self.editor_dir.as_deref()).map(Some)
        }
    }
}

pub(in crate::app) struct Browser {
    source: Source,
    catalog: Arc<Catalog>,
    nav: Arc<GameIndex>,
    rows: Vec<Row>,
    shown: Vec<usize>,
    query: String,
    duplicates: bool,
    selection: Option<Selection>,
    back: Vec<ResourceKey>,
    editor: Option<Editor>,
    graph: graph::Panel,
}

struct Row {
    label: String,
    search: String,
}

struct Selection {
    group: usize,
    placement: usize,
    variants: Vec<usize>,
    links: Links,
}

enum Action {
    Open(Location),
    Level(String),
    Jump(ResourceKey),
    Back,
    Refresh,
    Preview,
    Edit(Edit),
}

impl BrowserApp {
    pub(in crate::app) fn open_unique_assets(
        &mut self,
        game: Arc<GameInstance>,
        project: Option<Arc<Project>>,
    ) {
        // The database window owns a separate reader. Only reuse the editor
        // and its lock for an exact match of the project and snapshot.
        let mut game = game;
        if let Some(p) = &project
            && let Some(active) = self.game.as_ref()
            && self
                .project_root()
                .is_some_and(|root| crate::app::document::same_folder(&root, p.root()))
            && crate::app::document::same_folder(active.root(), game.root())
            && active.database().map(|db| db.snapshot_sha256())
                == game.database().map(|db| db.snapshot_sha256())
        {
            game = active.clone();
        }
        let editor_dir = self
            .game
            .as_ref()
            .filter(|g| Arc::ptr_eq(g, &game))
            .and_then(|_| self.workspace_dir());
        self.load_unique_assets(
            Source {
                game,
                project,
                editor_dir,
            },
            None,
        );
    }

    /// A comparison always reads the selected version without applying the
    /// active project's workspace, even if the snapshot fingerprint matches.
    pub(in crate::app) fn inspect_version(
        &mut self,
        snapshot: doctor_toolkit::asset_db::library::SnapshotInfo,
        key: ResourceKey,
    ) {
        self.run_task(
            tr("unique.loading").to_owned(),
            Touches::Nothing,
            move || {
                let source = Source {
                    game: Arc::new(GameInstance::from_database(snapshot.open()?)),
                    project: None,
                    editor_dir: None,
                };
                Browser::build(source, None, Some((String::new(), false, key, true)))
            },
            |app, end| match end {
                Ended::Done(browser) => app.unique_assets = Some(browser),
                Ended::Failed(error) => app.notify(Level::Error, error),
                Ended::Cancelled => {}
            },
        );
    }

    pub(in crate::app) fn open_dependencies(&mut self, key: ResourceKey) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let source = Source {
            game,
            project: None,
            editor_dir: self.workspace_dir(),
        };
        self.load_unique_assets(source, Some((String::new(), false, key, true)));
    }

    fn load_unique_assets(
        &mut self,
        source: Source,
        previous: Option<(String, bool, ResourceKey, bool)>,
    ) {
        let names = if source.editor_dir.is_none() {
            None
        } else {
            self.nav.index.clone()
        };
        self.run_task(
            tr("unique.loading").to_owned(),
            Touches::Nothing,
            move || Browser::build(source, names, previous),
            |app, end| match end {
                Ended::Done(browser) => app.unique_assets = Some(browser),
                Ended::Failed(error) => app.notify(Level::Error, error),
                Ended::Cancelled => {}
            },
        );
    }

    pub(in crate::app) fn unique_assets_window(&mut self, ctx: &egui::Context) {
        let Some(mut browser) = self.unique_assets.take() else {
            return;
        };
        if !browser.source.active(self) {
            return;
        }
        if browser.source.editor_dir.is_some()
            && let Some(editor) = browser.editor.as_mut()
            && let Some(ws) = self.workspace.as_ref()
            && editor.revision != ws.manifest().revision
        {
            editor.stale = true;
        }
        let mut open = true;
        let mut action = None;
        crate::app::theme::window(ctx, tr("unique.title"))
            .id(egui::Id::unique("unique-assets"))
            .open(&mut open)
            .default_size([970., 560.])
            .min_size([510., 320.])
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.job.is_none() && !self.mods.is_writing(), |ui| {
                    action = browser.ui(ui, self.direct && !browser.source.game.is_database());
                });
            });
        if !open {
            return;
        }
        match action {
            Some(Action::Jump(key)) => browser.jump(&key, true),
            Some(Action::Back) => {
                if let Some(key) = browser.back.pop() {
                    browser.jump(&key, false)
                }
            }
            Some(Action::Open(at)) => {
                self.open_resource_tab(at);
                self.asset_database.open = false;
                return;
            }
            Some(Action::Level(zone)) => {
                self.open_zones_in_level(vec![zone]);
                self.asset_database.open = false;
                return;
            }
            Some(Action::Preview) => {
                self.unique_assets = Some(browser);
                self.preview_unique();
                return;
            }
            Some(Action::Edit(edit)) => {
                self.unique_assets = Some(browser);
                self.edit_unique(edit);
                return;
            }
            Some(Action::Refresh) => {
                let previous = browser.previous();
                let source = browser.source.clone();
                self.unique_assets = Some(browser);
                self.load_unique_assets(source, previous);
                return;
            }
            None => {}
        }
        self.unique_assets = Some(browser);
    }
}

impl Browser {
    fn build(
        source: Source,
        nav: Option<Arc<GameIndex>>,
        previous: Option<(String, bool, ResourceKey, bool)>,
    ) -> Result<Self> {
        let workspace = source.workspace()?;
        let catalog = Arc::new(Catalog::build(&source.game, workspace.as_ref())?);
        work::check()?;
        let nav = nav
            .filter(|n| n.matches_game(&source.game))
            .unwrap_or_else(|| {
                work::stage(work::Stage::Reading, source.game.streams().len());
                let task = work::current();
                let cache =
                    doctor_toolkit::navigation::index::default_cache_file(source.game.root());
                Arc::new(
                    GameIndex::open(&source.game, cache.as_deref(), &|done, total| {
                        if let Some(task) = &task {
                            task.set(done, total);
                        }
                    })
                    .0,
                )
            });
        let mut graph = graph::Panel::default();
        let nav = if let Some(ws) = &workspace
            && ws.changes().next().is_some()
        {
            graph.changed.extend(ws.changes().map(|c| c.key.clone()));
            Arc::new(nav.with_workspace(&source.game, ws)?)
        } else {
            nav
        };
        graph.coverage = nav.dependency_coverage();
        let mut rows = Vec::with_capacity(catalog.groups.len());
        for group in &catalog.groups {
            work::check()?;
            let first = &group.placements[0].key;
            let mut title = None;
            let mut search = group.digest.clone();
            for placement in &group.placements {
                let key = &placement.key;
                search.push(' ');
                search.push_str(&key.to_string());
                if let Some(name) = nav.find_key(key).and_then(|id| nav.record(id).name()) {
                    title.get_or_insert(name);
                    search.push(' ');
                    search.push_str(name);
                }
            }
            let name = title
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{:08x}", first.name_id()));
            rows.push(Row {
                label: format!("{}  ·  {name}", first.type_name()),
                search: search.to_lowercase(),
            });
        }
        let mut browser = Self {
            source,
            catalog,
            nav,
            rows,
            shown: Vec::new(),
            query: String::new(),
            duplicates: false,
            selection: None,
            back: Vec::new(),
            editor: workspace.as_ref().map(Editor::new),
            graph,
        };
        if let Some((query, duplicates, key, graph)) = previous {
            browser.graph.visible = graph;
            browser.query = query;
            browser.duplicates = duplicates;
            browser.jump(&key, false);
            if graph && browser.selection.is_none() {
                return Err(doctor_toolkit::Error::InvalidArgument(trf(
                    "project.no_asset",
                    &[("key", &key)],
                )));
            }
        }
        browser.filter();
        if browser.selection.is_none()
            && let Some(&group) = browser.shown.first()
        {
            browser.select(group, 0);
        }
        Ok(browser)
    }

    fn previous(&self) -> Option<(String, bool, ResourceKey, bool)> {
        self.key().map(|k| {
            (
                self.query.clone(),
                self.duplicates,
                k.clone(),
                self.graph.visible,
            )
        })
    }

    fn filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        self.shown = self
            .rows
            .iter()
            .enumerate()
            .filter(|(i, row)| {
                (!self.duplicates || self.catalog.groups[*i].placements.len() > 1)
                    && words.iter().all(|word| row.search.contains(word))
            })
            .map(|(i, _)| i)
            .collect();
    }

    fn key(&self) -> Option<&ResourceKey> {
        let s = self.selection.as_ref()?;
        Some(&self.catalog.groups[s.group].placements[s.placement].key)
    }

    fn jump(&mut self, key: &ResourceKey, remember: bool) {
        let Some(group) = self.catalog.group_for(key) else {
            return;
        };
        let placement = self.catalog.groups[group]
            .placements
            .iter()
            .position(|p| &p.key == key || p.companions.contains(key))
            .unwrap_or_default();
        if remember && let Some(previous) = self.key().cloned() {
            if self.back.len() >= 200 {
                self.back.remove(0);
            }
            self.back.push(previous);
        }
        self.select(group, placement);
    }

    fn select(&mut self, group: usize, placement: usize) {
        let key = &self.catalog.groups[group].placements[placement].key;
        let variants = self.catalog.variants(key);
        let links = self.catalog.links(group, &self.nav);
        if let Some(editor) = &mut self.editor {
            editor.select(self.selection.as_ref().is_none_or(|s| s.group != group));
        }
        self.selection = Some(Selection {
            group,
            placement,
            variants,
            links,
        });
    }

    /// Only actual positions in the currently bound editor can be opened.
    /// A workspace addition may have no STR position until assembled.
    fn location(&self, p: &doctor_toolkit::asset_catalog::Placement) -> Option<Location> {
        (self.source.editor_dir.is_some()
            && p.resource != usize::MAX
            && self.source.game.streams().get(p.stream).is_some()
            && !self.editor.as_ref().is_some_and(|e| e.stale))
        .then_some(Location {
            stream: p.stream,
            resource: p.resource,
        })
    }

    fn ui(&mut self, ui: &mut egui::Ui, direct: bool) -> Option<Action> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.back.is_empty(), egui::Button::new(tr("content.back")))
                .clicked()
            {
                action = Some(Action::Back);
            }
            if ui.button(tr("unique.refresh")).clicked() {
                action = Some(Action::Refresh);
            }
            ui.toggle_value(&mut self.graph.visible, tr("unique.graph"));
            if let Some(db) = self.source.game.database()
                && let Some(name) = db.root().file_name()
            {
                ui.strong(trf(
                    "asset_library.version",
                    &[("name", &name.to_string_lossy())],
                ));
            }
            let path = self
                .source
                .project
                .as_ref()
                .map_or_else(|| self.source.game.root(), |p| p.root());
            ui.add(egui::Label::new(path.display().to_string()).truncate())
                .on_hover_text(path.display().to_string());
        });
        let editable = match &self.editor {
            Some(editor) if editor.stale => {
                ui.weak(tr("unique.stale"));
                false
            }
            Some(_) if direct => {
                ui.weak(tr("unique.direct"));
                false
            }
            Some(editor) => {
                editor.toolbar(ui, &mut action);
                true
            }
            None => {
                ui.weak(tr("unique.readonly"));
                false
            }
        };
        ui.separator();
        egui::Panel::left(egui::Id::unique("unique-tree"))
            .resizable(true)
            .default_size(345.)
            .min_size(185.)
            .max_size(ui.available_width() * 0.6)
            .show(ui, |ui| {
                let edit = ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.query)
                        .desired_width(f32::INFINITY)
                        .hint_text(tr("unique.filter")),
                );
                let toggle = ui.checkbox(&mut self.duplicates, tr("unique.duplicates"));
                if edit.changed() || toggle.changed() {
                    self.filter();
                }
                ui.weak(format!("{} / {}", self.shown.len(), self.rows.len()));
                let list = egui::ScrollArea::vertical()
                    .id_salt("groups")
                    .auto_shrink([false, false]);
                let list = if edit.changed() || toggle.changed() {
                    list.vertical_scroll_offset(0.)
                } else {
                    list
                };
                list.show_rows(ui, ROW_HEIGHT, self.shown.len(), |ui, range| {
                    for i in range {
                        let group = self.shown[i];
                        let g = &self.catalog.groups[group];
                        let title = format!("×{}   {}", g.placements.len(), self.rows[group].label);
                        let response = ui
                            .add(
                                egui::Button::selectable(
                                    self.selection.as_ref().is_some_and(|s| s.group == group),
                                    &title,
                                )
                                .truncate(),
                            )
                            .on_hover_text(&title);
                        if response.double_clicked() {
                            let place = self
                                .selection
                                .as_ref()
                                .filter(|s| s.group == group)
                                .map_or(0, |s| s.placement);
                            action = self.location(&g.placements[place]).map(Action::Open);
                        } else if response.clicked() {
                            self.select(group, 0);
                        }
                    }
                });
            });
        if let Some(s) = &self.selection {
            if self.graph.visible {
                let current = &self.catalog.groups[s.group].placements[s.placement];
                ui.horizontal_wrapped(|ui| {
                    if let Some(at) = self.location(current)
                        && ui.button(tr("unique.open")).clicked()
                    {
                        action = Some(Action::Open(at));
                    }
                    let name = current.key.to_string();
                    ui.add(egui::Label::new(&name).truncate())
                        .on_hover_text(&name);
                });
                return self
                    .graph
                    .ui(ui, s, &self.catalog, &self.nav, &self.rows[s.group].label)
                    .or(action);
            }
            let mut editor = self.editor.take();
            egui::ScrollArea::vertical()
                .id_salt(("details", s.group))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.details(
                        ui,
                        s,
                        &mut action,
                        if editable { editor.as_mut() } else { None },
                    );
                });
            self.editor = editor;
        } else {
            ui.weak(tr("asset_db.no_results"));
        }
        action
    }

    fn details(
        &self,
        ui: &mut egui::Ui,
        s: &Selection,
        action: &mut Option<Action>,
        mut editor: Option<&mut Editor>,
    ) {
        let g = &self.catalog.groups[s.group];
        let current = &g.placements[s.placement];
        ui.strong(&self.rows[s.group].label);
        ui.weak(format!(
            "{}  ·  SHA-256 {}",
            human_size(g.bytes),
            &g.digest[..16]
        ))
        .on_hover_text(&g.digest);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong(trf("unique.placements", &[("n", &g.placements.len())]));
            if let Some(at) = self.location(current) {
                if ui.button(tr("unique.open")).clicked() {
                    *action = Some(Action::Open(at));
                }
                if at.stream < self.nav.stream_count()
                    && self.nav.stream_records(at.stream).any(|id| {
                        self.nav.record(id).header.type_id
                            == doctor_toolkit::resource::logic::TYPE_SIMGROUP
                    })
                    && ui.button(tr("unique.level")).clicked()
                {
                    *action = Some(Action::Level(current.key.stream.clone()));
                }
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("placements")
            .max_height(155.)
            .show_rows(ui, ROW_HEIGHT, g.placements.len(), |ui, range| {
                for i in range {
                    let p = &g.placements[i];
                    let key = p.key.to_string();
                    ui.horizontal(|ui| {
                        if let Some(editor) = editor.as_deref_mut() {
                            editor.checkbox(ui, i);
                        }
                        let response = ui
                            .add(egui::Button::selectable(i == s.placement, &key).truncate())
                            .on_hover_text(&key);
                        if response.double_clicked() {
                            *action = self.location(p).map(Action::Open);
                        } else if response.clicked() {
                            *action = Some(Action::Jump(p.key.clone()));
                        }
                    });
                }
            });
        for k in &current.companions {
            ui.weak(format!("+ {k}"));
        }
        if let Some(editor) = editor {
            editor.form(ui, g, s.placement, action);
        }
        if s.variants.len() > 1 {
            ui.separator();
            ui.strong(tr("unique.variants"));
            for &id in &s.variants {
                let variant = &self.catalog.groups[id];
                let key = variant
                    .placements
                    .iter()
                    .find(|p| p.key.type_id == current.key.type_id && p.key.ids == current.key.ids)
                    .map(|p| &p.key)
                    .unwrap_or(&variant.placements[0].key);
                let name = format!(
                    "{}  ·  {}  ·  {}",
                    &variant.digest[..12],
                    human_size(variant.bytes),
                    key.stream
                );
                if ui.selectable_label(id == s.group, name).clicked() && id != s.group {
                    *action = Some(Action::Jump(key.clone()));
                }
            }
        }
        ui.separator();
        ui.weak(tr("unique.references"));
        for (label, keys) in [
            (tr("unique.uses"), &s.links.uses),
            (tr("unique.used_by"), &s.links.used_by),
        ] {
            ui.collapsing(format!("{label} ({})", keys.len()), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(label)
                    .max_height(165.)
                    .show_rows(ui, ROW_HEIGHT, keys.len(), |ui, range| {
                        for i in range {
                            let key = &keys[i];
                            let label = key.to_string();
                            if ui
                                .add_enabled(
                                    self.catalog.group_for(key).is_some(),
                                    egui::Button::selectable(false, &label).truncate(),
                                )
                                .on_hover_text(&label)
                                .clicked()
                            {
                                *action = Some(Action::Jump(key.clone()));
                            }
                        }
                    });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{fixture, frame, seen};
    use doctor_toolkit::asset_db::Database;
    use doctor_toolkit::hash::sdbm;
    use doctor_toolkit::testing as mini;

    #[test]
    fn unique_assets_filter_follow_links_and_leave_the_native_game() {
        let mut f = fixture("unique-native");
        let game = f.app.game.clone().unwrap();
        f.app.open_unique_assets(game, None);
        f.wait();
        let browser = f.app.unique_assets.as_mut().expect("native catalog");
        browser.query = format!("tg4h {:08X}", mini::TEXTURE_HASH);
        browser.filter();
        assert_eq!(browser.shown.len(), 1);
        browser.select(browser.shown[0], 0);
        let texture = browser.key().unwrap().clone();
        assert_eq!(texture.type_id, sdbm(b"tg4h"));
        let selected = browser.selection.as_ref().unwrap();
        let users = &selected.links.used_by;
        let material = users
            .iter()
            .find(|k| k.type_id == sdbm(b"material"))
            .unwrap()
            .clone();
        browser.jump(&material, true);
        assert_eq!(browser.key(), Some(&material));
        assert_eq!(browser.back.last(), Some(&texture));
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("unique.title")).is_empty());
        f.open_other_game();
        f.frame();
        assert!(f.app.unique_assets.is_none());
    }

    #[test]
    fn unique_assets_include_aliases_and_companions_in_database() {
        let mut f = fixture("unique-offline");
        let dir = f.game_dir();
        std::fs::copy(dir.join("gf2/level.str"), dir.join("gf2/second.str")).unwrap();
        let game = GameInstance::open(&dir).unwrap();
        let db = Database::build(&game, &f.base.join("db")).unwrap();
        let packed = Arc::new(GameInstance::from_database(db));
        f.app.open_unique_assets(packed, None);
        f.wait();
        let browser = f.app.unique_assets.as_mut().expect("standalone catalog");
        browser.query = "tg4h second".to_owned();
        browser.duplicates = true;
        browser.filter();
        assert_eq!(browser.shown.len(), 1);
        let group = browser.shown[0];
        let placements = &browser.catalog.groups[group].placements;
        assert_eq!(placements.len(), 2);
        let alias = placements[1].companions[0].clone();
        browser.jump(&alias, false);
        assert_eq!(browser.selection.as_ref().unwrap().placement, 1);
        assert_eq!(browser.selection.as_ref().unwrap().variants, vec![group]);
        assert!(browser.source.workspace().unwrap().is_none());
        f.frame();
    }
}
