//! Per-project document navigation. Panel layouts stay global. Only stable
//! resource keys are saved, never the transient indices used by the dock.
use super::{
    BrowserApp, Level,
    dock::{self, DockOp, Pane},
    docs::ResourceDoc,
    find_file,
};
use crate::reading::Reading;
use doctor_toolkit::workspace::{ResourceKey, store::sha256_hex};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui_tiles::Tile;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, io::Read, path::PathBuf};

const MAX_BYTES: usize = 2 << 20;
const MAX_TABS: usize = 128;

#[derive(Default, Clone, Serialize, Deserialize)]
struct Place {
    base: Option<String>,
    viewer: Option<(String, Reading)>,
    scroll: f32,
}

#[derive(Serialize, Deserialize)]
enum Tab {
    Asset(ResourceKey, Place),
    Stream(String, Option<ResourceKey>),
    Logic(String),
    Search(String),
    Level,
    Script,
    Movies,
    Knowledge,
    Balance,
    Learn,
}

#[derive(Default, Serialize, Deserialize)]
struct Snapshot {
    tabs: Vec<Tab>,
    active: Option<usize>,
    placement: Option<(ResourceKey, String)>,
}

#[derive(Default)]
pub(super) struct Session {
    path: Option<PathBuf>,
    written: Vec<u8>,
    waiting: HashMap<u64, Place>,
    selected: HashMap<u64, ResourceKey>,
    changed: HashMap<u64, String>,
    /// Why the tabs are not saved, already told. Saving is tried again
    /// every half a minute.
    told: Option<&'static str>,
}

fn tracked(p: &Pane) -> bool {
    matches!(
        p,
        Pane::Resource { .. } | Pane::Stream { .. } | Pane::Logic { .. } | Pane::Search { .. }
    )
}

// A user can rearrange tabs, so identifiers and the hash map iteration
// order are both unsuitable for matching surviving level views.
fn ordered_panes(tree: &egui_tiles::Tree<Pane>) -> Vec<(egui_tiles::TileId, &Pane)> {
    let mut panes = Vec::new();
    let mut stack: Vec<_> = tree.root().into_iter().collect();
    while let Some(tile) = stack.pop() {
        match tree.tiles.get(tile) {
            Some(Tile::Container(c)) => {
                let at = stack.len();
                stack.extend(c.children().copied());
                stack[at..].reverse();
            }
            Some(Tile::Pane(p)) => panes.push((tile, p)),
            None => {}
        }
    }
    panes
}

impl Session {
    pub(super) fn retain(&mut self, ids: &std::collections::HashSet<u64>) {
        self.waiting.retain(|id, _| ids.contains(id));
        self.selected.retain(|id, _| ids.contains(id));
        self.changed.retain(|id, _| ids.contains(id));
    }
}
impl BrowserApp {
    fn session_path(&self) -> Option<PathBuf> {
        let doc = self.document.as_ref()?;
        let root = fs::canonicalize(&doc.root).ok()?;
        let mut bytes = root.as_os_str().as_encoded_bytes().to_vec();
        bytes.push(0);
        bytes.extend_from_slice(doc.id.as_bytes());
        bytes.push(0);
        if let Some(db) = self.game.as_ref()?.database() {
            bytes.extend_from_slice(db.snapshot_sha256().as_bytes());
        }
        Some(
            self.store
                .dir
                .as_ref()?
                .join("tabs-v1")
                .join(format!("{}.json", sha256_hex(&bytes))),
        )
    }

    fn tab_snapshot(&self, pane: &Pane) -> Option<Tab> {
        Some(match pane {
            Pane::Resource { id, key } => {
                let (key, place) = if let Some(doc) = self.docs.get(id) {
                    let viewer = doc
                        .views
                        .iter()
                        .find_map(|(name, v)| v.reading().map(|pos| (name.to_string(), pos)));
                    (
                        doc.key.clone()?,
                        Place {
                            viewer,
                            base: self
                                .session
                                .changed
                                .get(id)
                                .cloned()
                                .or_else(|| doc.recovery_base.clone()),
                            scroll: doc.scroll,
                        },
                    )
                } else {
                    (
                        key.parse().ok()?,
                        self.session.waiting.get(id).cloned().unwrap_or_default(),
                    )
                };
                Tab::Asset(key, place)
            }
            Pane::Stream { id, path } => {
                let selected = self
                    .streams
                    .get(id)
                    .and_then(|tab| {
                        self.key_of(crate::nav::Location {
                            stream: tab.stream.as_ref()?.game_index,
                            resource: tab.selected?,
                        })
                    })
                    .or_else(|| self.session.selected.get(id).cloned());
                Tab::Stream(path.clone()?, selected)
            }
            Pane::Logic { id, scope } => Tab::Logic(
                self.logics
                    .get(id)
                    .map_or(scope.as_str(), |l| l.scope())
                    .to_owned(),
            ),
            Pane::Search { query, .. } => Tab::Search(query.clone()),
            Pane::Level { .. } => Tab::Level,
            Pane::Script => Tab::Script,
            Pane::Movies => Tab::Movies,
            Pane::Knowledge => Tab::Knowledge,
            Pane::Balance => Tab::Balance,
            Pane::Learn => Tab::Learn,
            _ => return None,
        })
    }

    pub(super) fn save_project_tabs(&mut self) {
        let Some(path) = self.session.path.as_ref() else {
            return;
        };
        if self
            .dock_ops
            .iter()
            .any(|op| matches!(op, DockOp::Open(p) if tracked(p)))
            || self.dock.is_none()
        {
            return;
        }
        let mut tree = self.dock.take().unwrap();
        self.sync_descriptors(&mut tree);
        let mut saved = Snapshot {
            placement: self.project_placement(),
            ..Default::default()
        };
        for (tile, pane) in ordered_panes(&tree) {
            if let Some(tab) = self.tab_snapshot(pane) {
                if self.active_doc == Some(tile) {
                    saved.active = Some(saved.tabs.len());
                }
                saved.tabs.push(tab);
            }
        }
        self.dock = Some(tree);
        let Ok(bytes) = serde_json::to_vec(&saved) else {
            return;
        };
        if bytes == self.session.written {
            self.session.told = None;
            return;
        }
        if saved.tabs.len() > MAX_TABS || bytes.len() > MAX_BYTES {
            self.tabs_not_saved("tabs.limit", tr("tabs.limit").into());
            return;
        }
        match crate::settings::write_atomic(path, &bytes) {
            Ok(()) => {
                self.session.written = bytes;
                self.session.told = None;
            }
            Err(e) => self.tabs_not_saved("tabs.error", trf("tabs.error", &[("error", &e)])),
        }
    }

    /// Warns once until the tabs are saved again or the reason changes.
    fn tabs_not_saved(&mut self, reason: &'static str, text: String) {
        if self.session.told.replace(reason) != Some(reason) {
            self.notify(Level::Warning, text);
        }
    }

    pub(super) fn leave_project_tabs(&mut self) {
        self.save_project_tabs();
        if self.document.is_some() && self.store.dir.is_some() {
            self.clear_project_tabs();
        }
        self.session = Session::default();
    }

    fn clear_project_tabs(&mut self) {
        self.dock_ops
            .retain(|op| !matches!(op, DockOp::Open(p) if tracked(p)));
        if let Some(tree) = self.dock.as_mut() {
            while let Some(tile) = dock::find(tree, tracked) {
                if self.maximized == Some(tile) {
                    self.maximized = None;
                }
                dock::close(tree, tile);
            }
            self.forget_closed_tabs();
        }
        self.focus_stream = None;
        self.details = None;
    }

    pub(super) fn restore_project_tabs(&mut self) {
        let Some(path) = self.session_path() else {
            return;
        };
        self.session = Session {
            path: Some(path.clone()),
            ..Default::default()
        };
        self.clear_project_tabs();
        let mut bytes = Vec::new();
        let data = match fs::File::open(&path) {
            Ok(file) => file
                .take((MAX_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .ok()
                .filter(|&n| n <= MAX_BYTES)
                .and_then(|_| serde_json::from_slice::<Snapshot>(&bytes).ok())
                .filter(|s| s.tabs.len() <= MAX_TABS),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => None,
        };
        let Some(saved) = data else {
            // Do not truncate a damaged or newer session on autosave.
            self.session.path = None;
            self.notify(Level::Warning, tr("tabs.bad").into());
            return;
        };
        self.session.written = bytes;
        // Level and standalone tools stay alive across workspace switches.
        // Reuse them, including the script's independent undo stack. Level
        // zones and camera already have their own project persistence.
        let levels: Vec<_> = self
            .dock
            .iter()
            .flat_map(ordered_panes)
            .filter_map(|(_, p)| {
                if let Pane::Level { id } = p {
                    Some(*id)
                } else {
                    None
                }
            })
            .collect();
        let mut levels = levels.into_iter();
        let mut active = None;
        let mut skipped = 0;
        for (n, tab) in saved.tabs.into_iter().enumerate() {
            let id = self.new_pane_id();
            let pane = match tab {
                Tab::Asset(key, place) => {
                    let key = key.to_string();
                    if self.locate_key(&key).is_none() {
                        skipped += 1;
                        continue;
                    }
                    self.session.waiting.insert(id, place);
                    Pane::Resource { id, key }
                }
                Tab::Stream(path, selection) => {
                    if self
                        .game
                        .as_ref()
                        .and_then(|game| find_file(game, &path))
                        .is_none()
                    {
                        skipped += 1;
                        continue;
                    }
                    if let Some(key) = selection {
                        self.session.selected.insert(id, key);
                    }
                    Pane::Stream {
                        id,
                        path: Some(path),
                    }
                }
                Tab::Level => {
                    if let Some(existing) = levels.next() {
                        if saved.active == Some(n) {
                            active = Some(DockOp::Focus(existing));
                        }
                        continue;
                    }
                    Pane::Level { id }
                }
                Tab::Script => Pane::Script,
                Tab::Movies => Pane::Movies,
                Tab::Knowledge => Pane::Knowledge,
                Tab::Balance => Pane::Balance,
                Tab::Learn => Pane::Learn,
                Tab::Logic(scope) => Pane::Logic { id, scope },
                Tab::Search(query) => Pane::Search { id, query },
            };
            if saved.active == Some(n) {
                active = Some(if pane.id().is_some() {
                    DockOp::Focus(id)
                } else {
                    DockOp::Open(pane.clone())
                });
            }
            if pane.id().is_some()
                || self
                    .dock
                    .as_ref()
                    .is_none_or(|tree| dock::find(tree, |p| *p == pane).is_none())
            {
                self.dock_ops.push(DockOp::Open(pane));
            }
        }
        if let Some(op) = active {
            self.dock_ops.push(op);
        }
        if let Some((key, entry)) = saved.placement {
            self.project_restore_placement(key, entry);
        }
        if skipped > 0 {
            self.notify(Level::Warning, trf("tabs.missing", &[("count", &skipped)]));
        }
    }

    pub(super) fn resume_stream(&mut self, id: u64) {
        if let Some(key) = self.session.selected.remove(&id)
            && let Some(loc) = self.locate_key(&key.to_string())
            && let Some(tab) = self.streams.get_mut(&id)
            && tab
                .stream
                .as_ref()
                .is_some_and(|s| s.game_index == loc.stream)
        {
            tab.selected = Some(loc.resource);
            tab.scroll_to = tab.selected;
        }
    }

    pub(super) fn resume_asset(&mut self, id: u64, doc: &mut ResourceDoc) {
        let Some(place) = self.session.waiting.remove(&id) else {
            return;
        };
        if let Some(base) = place.base
            && doc.recovery_base.as_ref() != Some(&base)
        {
            self.session.changed.insert(id, base);
            return;
        }
        doc.scroll = place.scroll.clamp(0.0, 100_000_000.0);
        doc.restore_scroll = true;
        if let Some((viewer, reading)) = place.viewer
            && let Some((_, view)) = doc.views.iter_mut().find(|(name, _)| *name == viewer)
        {
            view.resume_reading(reading);
        }
    }

    pub(super) fn session_difference(&mut self, ui: &mut egui::Ui, id: u64, doc: &ResourceDoc) {
        if let Some(previous) = self.session.changed.get(&id) {
            let mut accept = false;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(crate::changes_view::CONFLICT, tr("tabs.changed"));
                ui.menu_button(tr("tabs.compare"), |ui| {
                    ui.label(tr("tabs.before"));
                    ui.monospace(previous);
                    ui.label(tr("tabs.now"));
                    ui.monospace(doc.recovery_base.as_deref().unwrap_or("—"));
                    if ui.button(tr("tabs.changes")).clicked() {
                        self.dock_ops.push(DockOp::ShowPanel(Pane::Changes));
                        ui.close();
                    }
                });
                accept = ui.button(tr("tabs.accept")).clicked();
            });
            if accept {
                self.session.changed.remove(&id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::shell_tests::{fixture, headless},
        settings::Store,
    };

    #[test]
    fn restart_restores_each_project_and_skips_a_missing_stream() {
        let mut f = fixture("per-project-tabs");
        let dir = f.base.join("settings");
        f.app.store.dir = Some(dir.clone());
        let first = f.base.join("first");
        let second = f.base.join("second");
        f.app.new_document(&first, false, &f.ctx).unwrap();
        let loc = f.strings();
        let id = f.app.open_resource_tab(loc);
        let other = f.app.new_pane_id();
        f.app.dock_ops.push(DockOp::Open(Pane::Search {
            id: other,
            query: "other".into(),
        }));
        f.app.dock_ops.push(DockOp::Focus(id));
        f.app.apply_dock_ops();
        let doc = f.app.docs.get_mut(&id).unwrap();
        let view = &mut doc
            .views
            .iter_mut()
            .find(|(_, v)| v.reading().is_some())
            .unwrap()
            .1;
        let mut place = Reading::default();
        place.filter = "test".into();
        place.cursor = Some(3);
        place.offset = [0., 42.];
        view.resume_reading(place);
        f.app.save_settings();
        let path = f.app.session.path.clone().unwrap();
        f.app.new_document(&second, false, &f.ctx).unwrap();
        assert_ne!(f.app.session.path.as_ref(), Some(&path));
        let id = f.app.new_pane_id();
        f.app.dock_ops.push(DockOp::Open(Pane::Search {
            id,
            query: "two".into(),
        }));
        f.app.apply_dock_ops();
        f.app.save_settings();
        let mut saved: Snapshot = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(matches!(saved.tabs[saved.active.unwrap()], Tab::Asset(..)));
        saved.tabs.push(Tab::Stream("missing.file".into(), None));
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        (f.ctx, f.app) = headless(Store { dir: Some(dir) });
        f.app.settings.game_mut(&f.game_dir()).skip_first_run = true;
        f.app.level_preset_used = true;
        f.open(&f.game_dir());
        f.app.open_document(first, &f.ctx);
        f.wait();
        f.app.apply_dock_ops();
        let tree = f.app.dock.as_ref().unwrap();
        assert!(dock::find(tree, |p| matches!(p, Pane::Stream { .. })).is_none());
        let Some(Pane::Resource { id, .. }) = dock::pane(tree, f.app.active_doc.unwrap()) else {
            panic!("wrong active tab")
        };
        let id = *id;
        let mut doc = f.app.load_doc(f.strings(), None);
        f.app.resume_asset(id, &mut doc);
        let reading = doc.views.iter().find_map(|(_, v)| v.reading()).unwrap();
        assert_eq!(reading.filter, "test");
        assert_eq!(reading.cursor, Some(3));
        assert_eq!(reading.offset, [0., 42.]);
        f.app.open_document(second, &f.ctx);
        f.wait();
        f.app.apply_dock_ops();
        let tree = f.app.dock.as_ref().unwrap();
        assert!(
            matches!(dock::pane(tree,f.app.active_doc.unwrap()),Some(Pane::Search{query,..}) if query=="two")
        );
        assert!(dock::find(tree, |p| matches!(p, Pane::Resource { .. })).is_none());
    }

    #[test]
    fn returning_to_the_level_reuses_the_view_and_restores_its_focus() {
        let mut f = fixture("tabs-level");
        f.app.store.dir = Some(f.base.join("settings"));
        let project = f.base.join("first");
        f.app.new_document(&project, false, &f.ctx).unwrap();
        let older = f.app.new_pane_id();
        let id = f.app.new_pane_id();
        f.app.dock_ops.push(DockOp::Open(Pane::Level { id }));
        f.app.dock_ops.push(DockOp::Open(Pane::Level { id: older }));
        f.app.open_resource_tab(f.strings());
        f.app.dock_ops.push(DockOp::Focus(id));
        f.app.apply_dock_ops();
        f.app.close_document_now(&f.ctx);
        f.app.open_document(project, &f.ctx);
        f.wait();
        f.app.apply_dock_ops();
        let tree = f.app.dock.as_ref().unwrap();
        assert_eq!(
            dock::documents(tree)
                .iter()
                .filter(|p| matches!(p, Pane::Level { .. }))
                .count(),
            2
        );
        assert!(
            matches!(dock::pane(tree,f.app.active_doc.unwrap()),Some(Pane::Level{id:restored}) if *restored==id)
        );
    }

    #[test]
    fn stream_selection_waits_for_the_restored_pane_to_load() {
        use doctor_toolkit::testing as mini;
        let mut f = fixture("tabs-stream");
        f.app.store.dir = Some(f.base.join("settings"));
        let project = f.base.join("first");
        f.app.new_document(&project, false, &f.ctx).unwrap();
        let loc = f.at(mini::LEVEL, mini::MATERIAL);
        f.app
            .open_file(crate::app::FileSel::Stream(loc.stream), true);
        f.app.apply_dock_ops();
        let id = f.app.focus_stream.unwrap();
        f.app.streams.get_mut(&id).unwrap().selected = Some(loc.resource);
        f.app.save_settings();
        f.app.close_document_now(&f.ctx);
        f.app.open_document(project, &f.ctx);
        f.wait();
        f.app.apply_dock_ops();
        assert_eq!(f.app.session.selected.len(), 1);
        // Autosave before the first draw must keep the selection.
        f.app.save_settings();
        f.frame();
        f.frame();
        let restored = f.app.focus_stream.unwrap();
        assert_ne!(restored, id);
        assert_eq!(f.app.streams[&restored].selected, Some(loc.resource));
        assert!(f.app.session.selected.is_empty());
    }

    #[test]
    fn tabs_that_cannot_be_saved_are_told_about_once() {
        let mut f = fixture("tabs-told");
        f.app.store.dir = Some(f.base.join("settings"));
        f.app
            .new_document(&f.base.join("first"), false, &f.ctx)
            .unwrap();
        f.frame();
        f.app.save_settings();
        let path = f.app.session.path.clone().unwrap();
        // A folder in the place of the file cannot be replaced.
        let block = |f: &mut crate::app::shell_tests::Fixture| {
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            f.app.session.written.clear();
        };
        let told = |f: &crate::app::shell_tests::Fixture| {
            let prefix = tr("tabs.error").split('{').next().unwrap();
            (f.app.notes.entries.iter())
                .filter(|e| e.text.starts_with(prefix))
                .count()
        };
        assert!(path.is_file());
        assert_eq!(told(&f), 0);
        block(&mut f);
        for _ in 0..3 {
            f.app.save_settings();
        }
        assert_eq!(told(&f), 1);
        // Saved again, and lost again: news once more.
        fs::remove_dir(&path).unwrap();
        f.app.save_settings();
        assert!(path.is_file());
        block(&mut f);
        for _ in 0..3 {
            f.app.save_settings();
        }
        assert_eq!(told(&f), 2);
    }

    #[test]
    fn replaced_bytes_block_old_positions_and_corrupt_state_is_preserved() {
        let mut f = fixture("tabs-replaced");
        f.app.store.dir = Some(f.base.join("settings"));
        f.app
            .new_document(&f.base.join("first"), false, &f.ctx)
            .unwrap();
        let mut doc = f.app.load_doc(f.strings(), None);
        f.app.session.waiting.insert(
            10,
            Place {
                base: Some("old".into()),
                scroll: 42.,
                viewer: None,
            },
        );
        f.app.resume_asset(10, &mut doc);
        assert_eq!(doc.scroll, 0.);
        assert_eq!(f.app.session.changed[&10], "old");
        let path = f.app.session.path.clone().unwrap();
        crate::settings::write_atomic(&path, b"{").unwrap();
        f.app.restore_project_tabs();
        f.app.save_settings();
        assert_eq!(fs::read(path).unwrap(), b"{");
    }
}
