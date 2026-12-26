//! Open stream files and opened resources.
//!
//! Every tab reads stream files through one [`StreamCache`], so that all of
//! them can be released before the game files are replaced (apply, revert,
//! mods, restore) and opened again afterwards. A [`ResourceDoc`] is one
//! resource with the views of the registry ([`crate::views`]); the Details
//! panel shows one, resource tabs show the others.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use doctor_toolkit::game::{GameInstance, StreamFile};
use doctor_toolkit::resource::anim::TYPE_BNK;
use doctor_toolkit::resource::mesh::TYPE_MESH;
use doctor_toolkit::workspace::ResourceKey;
use doctor_toolkit_mods::i18n::{tr, trf};

use super::{AUTO_PREVIEW_LIMIT, BrowserApp, FileSel, OpenStream};
use crate::nav::Location;
use crate::views::{
    self, Carried, ResourceViewer, Unchanged, ViewAction, ViewContext, ViewSource, Views,
};

/// Stream files opened by the tabs.
#[derive(Default)]
pub(super) struct StreamCache {
    open: HashMap<usize, Arc<StreamFile>>,
    /// The game files are being written: nothing may be opened.
    released: bool,
}

impl StreamCache {
    pub fn get(&mut self, game: &GameInstance, stream: usize) -> Result<Arc<StreamFile>, String> {
        if self.released {
            return Err(tr("docs.being_written").to_owned());
        }
        if let Some(file) = self.open.get(&stream) {
            return Ok(file.clone());
        }
        let file = Arc::new(game.open_stream(stream).map_err(|e| e.to_string())?);
        self.open.insert(stream, file.clone());
        Ok(file)
    }

    /// The file of `stream` if it is open.
    pub fn peek(&self, stream: usize) -> Option<&Arc<StreamFile>> {
        self.open.get(&stream)
    }

    /// Closes every file and refuses to open any until [`Self::resume`].
    pub fn release(&mut self) {
        self.open.clear();
        self.released = true;
    }

    pub fn resume(&mut self) {
        self.released = false;
    }

    pub fn is_released(&self) -> bool {
        self.released
    }

    /// Forgets every file, e.g. for another game.
    pub fn clear(&mut self) {
        self.open.clear();
        self.released = false;
    }

    /// Closes the files no tab shows.
    pub fn retain(&mut self, keep: impl Fn(usize) -> bool) {
        self.open.retain(|&stream, _| keep(stream));
    }
}

/// An opened resource and its views.
pub(super) struct ResourceDoc {
    pub loc: Location,
    /// The resource, wherever it is in its stream after a change.
    pub key: Option<ResourceKey>,
    pub type_id: u32,
    pub size: usize,
    pub views: Views,
    /// Data for the hex view: loaded with the resource unless it is large or
    /// a view fills the panel, otherwise on request.
    pub hex: Option<Result<Vec<u8>, String>>,
    /// Why the resource cannot be shown.
    pub error: Option<String>,
    /// Unsaved edits that met a change made elsewhere: nothing of the
    /// resource is recorded until the user chose.
    pub conflict: Option<Carried>,
    /// Exact bytes the editable text came from, stable across restarts.
    pub recovery_base: Option<String>,
    pub scroll: f32,
    pub restore_scroll: bool,
    /// What the views were loaded from.
    stamp: Stamp,
}

/// What the views of a resource were loaded from, to know which of them are
/// still true.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Stamp {
    /// The data of the resource, and what the workspace says about it.
    own: u64,
    /// Everything else: the operations of the workspace, the game files and
    /// the index.
    others: u64,
    /// [`BrowserApp::docs_seen`] when it was loaded.
    seen: u64,
}

impl ResourceDoc {
    pub fn empty(loc: Location) -> Self {
        Self {
            loc,
            key: None,
            type_id: 0,
            size: 0,
            views: Vec::new(),
            hex: None,
            error: None,
            conflict: None,
            recovery_base: None,
            scroll: 0.0,
            restore_scroll: false,
            stamp: Stamp::default(),
        }
    }

    /// Whether a view holds edits that are not recorded yet.
    pub fn has_unsaved_edits(&self) -> bool {
        self.views.iter().any(|(_, v)| v.has_unsaved_edits())
    }

    pub fn hides_hex(&self) -> bool {
        self.views.iter().any(|(_, v)| v.hides_hex())
    }
}

/// Unsaved edits of a resource that is not shown: it was replaced in the
/// Details panel by another one, or is gone from the workspace. They come
/// back when the resource is opened again.
pub(super) struct Parked {
    pub key: ResourceKey,
    pub title: String,
    pub recovery_base: Option<String>,
    pub views: Views,
}

/// Stands for a view whose edits were given up: hands over its place in the
/// resource and nothing else.
struct Forgotten(RefCell<Option<Box<dyn Any>>>);

impl ResourceViewer for Forgotten {
    fn show(&mut self, _: &mut egui::Ui, _: &mut ViewContext<'_>) -> Option<ViewAction> {
        None
    }

    fn state(&self) -> Option<Box<dyn Any>> {
        self.0.take()
    }
}

/// The first lines of a list, selectable, the rest as a number.
fn short_list(ui: &mut egui::Ui, items: &[String]) {
    const SHOWN: usize = 8;
    for item in items.iter().take(SHOWN) {
        ui.add(egui::Label::new(egui::RichText::new(item).monospace()).wrap());
    }
    if items.len() > SHOWN {
        ui.label(format!("+{}", items.len() - SHOWN))
            .on_hover_text(items[SHOWN..].join("\n"));
    }
}

impl BrowserApp {
    /// Loads resource `loc` with every view that applies. `previous` is the
    /// doc it replaces: of the same resource, its views stay or hand over
    /// their state and unsaved edits; of another one, its unsaved edits are
    /// parked ([`Parked`]).
    pub(super) fn load_doc(&mut self, loc: Location, previous: Option<ResourceDoc>) -> ResourceDoc {
        let key = self.key_of(loc);
        let previous = match previous {
            // The files are being written: nothing can be read, nothing changed.
            Some(p) if key.is_none() && p.loc == loc => {
                return ResourceDoc {
                    error: Some(self.why_no_resource(loc)),
                    ..p
                };
            }
            Some(p) if p.key.is_some() && p.key == key => Some(p),
            Some(p) => {
                self.park(p);
                None
            }
            None => None,
        };
        let mut doc = ResourceDoc::empty(loc);
        let (Some(game), Some(key)) = (self.game.clone(), key) else {
            doc.error = Some(self.why_no_resource(loc));
            return doc;
        };
        let file = match self.files.get(&game, loc.stream) {
            Ok(file) => file,
            Err(error) => {
                doc.error = Some(error);
                return doc;
            }
        };
        let header = file.layout().resources[loc.resource].header;
        doc.type_id = header.type_id;
        doc.size = header.data_size as usize;
        if (header.type_id == TYPE_MESH
            || header.type_id == TYPE_BNK
            || header.type_id == doctor_toolkit::resource::treemodel::TYPE_TREE)
            && self.assets.is_none()
            && let Some(index) = &self.index
        {
            self.assets = Some(doctor_toolkit::game::GameAssets::new(game.clone(), index));
        }
        let mut stamp = Stamp {
            own: 0,
            others: self.others_stamp(),
            seen: self.docs_seen,
        };
        if self
            .sides
            .as_ref()
            .is_none_or(|(at, _)| *at != stamp.others)
        {
            let before = self.sides.take().map(|(_, s)| s).unwrap_or_default();
            let mut sides = views::Sides::of(&game, self.workspace.as_ref(), &before);
            sides.files = self.files_seen;
            self.sides = Some((stamp.others, std::rc::Rc::new(sides)));
        }
        let sides = self.sides.as_ref().expect("made above").1.clone();
        let mut none = doctor_toolkit::export::gltf::NoAssets;
        let assets: &mut dyn doctor_toolkit::export::gltf::AssetSource = match &mut self.assets {
            Some(assets) => assets,
            None => &mut none,
        };
        let mut source = ViewSource {
            game: &game,
            stream_index: loc.stream,
            stream: &file,
            index: loc.resource,
            type_id: header.type_id,
            workspace: self.workspace.as_ref(),
            ws_status: self.ws_status.as_ref(),
            sides: &sides,
            assets,
            gpu: self.gpu.as_ref(),
            resources: self.index.as_ref(),
        };
        let data = source.data(loc.resource);
        // The session comparison and the reload stamp share a single pass
        // over the resource, including resources without an editable view.
        doc.recovery_base = data
            .as_deref()
            .ok()
            .map(doctor_toolkit::workspace::store::sha256_hex);
        stamp.own = {
            let mut hasher = DefaultHasher::new();
            doc.recovery_base.hash(&mut hasher);
            data.as_ref().err().hash(&mut hasher);
            let change = source.workspace.and_then(|ws| ws.change(&key));
            change
                .map(|c| (&c.original.sha256, c.original.size))
                .hash(&mut hasher);
            hasher.finish()
        };
        let (previous_views, unchanged, had_hex) = match previous {
            Some(p) => {
                doc.conflict = p.conflict;
                // A view can hold the place of its resource in the game.
                let own = p.stamp.own == stamp.own && p.loc == loc;
                let unchanged = Unchanged {
                    own,
                    others: own && p.stamp.others == stamp.others,
                };
                let had_hex = p.hex.is_some();
                if own {
                    doc.scroll = p.scroll;
                    doc.restore_scroll = p.restore_scroll;
                    doc.hex = p.hex;
                }
                (p.views, unchanged, had_hex)
            }
            None => (Vec::new(), Unchanged::default(), false),
        };
        // Unsaved edits of an earlier visit come back.
        let parked = self
            .parked
            .iter()
            .position(|p| p.key == key)
            .filter(|_| !previous_views.iter().any(|(_, v)| v.has_unsaved_edits()));
        let (previous_views, unchanged) = match parked {
            Some(i) => (self.parked.swap_remove(i).views, Unchanged::default()),
            None => (previous_views, unchanged),
        };
        let (views, carried) = views::load_all(&mut source, previous_views, unchanged);
        doc.views = views;
        if !carried.is_whole() {
            doc.conflict.get_or_insert_default().add(carried);
        }
        // Game-logic views fill the panel; their hex view is loaded on request.
        if doc.hex.is_none() && ((doc.size <= AUTO_PREVIEW_LIMIT && !doc.hides_hex()) || had_hex) {
            doc.hex = Some(data);
        }
        doc.key = Some(key);
        doc.stamp = stamp;
        doc
    }

    /// Why `loc` cannot be shown.
    fn why_no_resource(&mut self, loc: Location) -> String {
        let Some(game) = self.game.clone() else {
            return tr("files.no_game").to_owned();
        };
        let Some(file) = game.streams().get(loc.stream) else {
            return tr("doc.not_found").to_owned();
        };
        match self.files.get(&game, loc.stream) {
            Err(error) => error,
            Ok(_) => trf(
                "docs.no_resource",
                &[("stream", &file.rel_path), ("index", &loc.resource)],
            ),
        }
    }

    /// Stands for everything a view can show besides its own resource.
    fn others_stamp(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        if let Some(ws) = &self.workspace {
            ws.dir().hash(&mut hasher);
            ws.head().hash(&mut hasher);
            for op in &ws.operations()[..ws.head()] {
                (op.seq, &op.label).hash(&mut hasher);
            }
        }
        self.files_seen.hash(&mut hasher);
        self.index
            .as_ref()
            .map(|i| Arc::as_ptr(i).addr())
            .hash(&mut hasher);
        self.assets.is_some().hash(&mut hasher);
        hasher.finish()
    }

    /// Loads an opened resource again, where it is now.
    pub(super) fn reload_doc(&mut self, doc: ResourceDoc) -> ResourceDoc {
        let loc = match &doc.key {
            Some(key)
                if self.key_of(doc.loc).as_ref() != Some(key) && !self.files.is_released() =>
            {
                self.locate_key(&key.to_string())
            }
            _ => Some(doc.loc),
        };
        match loc {
            Some(loc) => self.load_doc(loc, Some(doc)),
            // It is gone (an undone "new resource", a mod): its place now
            // belongs to another resource, or to none.
            None => {
                let mut gone = ResourceDoc::empty(doc.loc);
                gone.key.clone_from(&doc.key);
                let key = doc.key.as_ref().map(ToString::to_string);
                gone.error = Some(trf("docs.gone", &[("key", &key.unwrap_or_default())]));
                self.park(doc);
                gone
            }
        }
    }

    /// Gives up the unsaved edits of `doc` for what is recorded.
    pub(super) fn discard_edits(&mut self, doc: &mut ResourceDoc) {
        let loc = doc.loc;
        for (_, view) in &mut doc.views {
            if view.has_unsaved_edits() {
                *view = Box::new(Forgotten(RefCell::new(view.state())));
            }
        }
        doc.conflict = None;
        doc.stamp = Stamp::default();
        let old = std::mem::replace(doc, ResourceDoc::empty(loc));
        *doc = self.load_doc(loc, Some(old));
    }

    /// Edits that met a change made elsewhere: what they are, and the two
    /// ways out. Shown over the views of the resource.
    pub(super) fn conflict_bar(&mut self, ui: &mut egui::Ui, doc: &mut ResourceDoc) {
        // The views show the game's data of a resource the edits take out.
        let removed = (self.workspace.as_ref())
            .zip(doc.key.as_ref())
            .and_then(|(ws, key)| ws.change(key))
            .is_some_and(|c| c.removed);
        if removed {
            ui.colored_label(crate::changes_view::CONFLICT, tr("doc.removed"));
        }
        let Some(conflict) = &doc.conflict else {
            return;
        };
        let (mut keep, mut take) = (false, false);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !conflict.conflicts.is_empty() {
                ui.colored_label(crate::changes_view::CONFLICT, tr("draft.conflict"));
                short_list(ui, &conflict.conflicts);
            }
            if !conflict.lost.is_empty() {
                ui.colored_label(crate::changes_view::CONFLICT, tr("draft.lost"));
                short_list(ui, &conflict.lost);
            }
            ui.horizontal_wrapped(|ui| {
                keep = ui
                    .button(tr("draft.keep"))
                    .on_hover_text(tr("draft.keep_hint"))
                    .clicked();
                take = ui
                    .button(tr("draft.take"))
                    .on_hover_text(tr("draft.take_hint"))
                    .clicked();
            });
        });
        if keep {
            doc.conflict = None;
        } else if take {
            self.discard_edits(doc);
        }
    }

    /// Holds back an action that records edits which met a change made
    /// elsewhere, until the user chose ([`Self::conflict_bar`]).
    pub(super) fn hold_conflict(
        &mut self,
        doc: &ResourceDoc,
        action: Option<super::browse::DocAction>,
    ) -> Option<super::browse::DocAction> {
        use super::browse::DocAction;
        match action {
            Some(DocAction::View(a)) if doc.conflict.is_some() && a.records() => {
                self.notify(super::Level::Warning, tr("draft.choose").to_owned());
                None
            }
            action => action,
        }
    }

    /// The unsaved edits of a doc that is not shown any more go to another
    /// place that shows its resource, or are kept until it is opened again.
    pub(super) fn park(&mut self, mut doc: ResourceDoc) {
        if !doc.has_unsaved_edits() || self.hand_over_draft(&mut doc) {
            return;
        }
        let title = self.doc_title(&doc);
        let Some(key) = doc.key else { return };
        self.notify(
            super::Level::Warning,
            trf("draft.parked", &[("title", &title), ("key", &key)]),
        );
        self.parked.retain(|p| p.key != key);
        self.parked.push(Parked {
            key,
            title,
            recovery_base: doc
                .conflict
                .is_none()
                .then_some(doc.recovery_base)
                .flatten(),
            views: doc.views,
        });
    }

    /// Loads the hex view of a doc that did not get it automatically.
    pub(super) fn load_hex(&mut self, doc: &mut ResourceDoc) {
        let Some(game) = self.game.clone() else {
            return;
        };
        let Ok(file) = self.files.get(&game, doc.loc.stream) else {
            return;
        };
        let mut none = doctor_toolkit::export::gltf::NoAssets;
        let source = ViewSource {
            game: &game,
            stream_index: doc.loc.stream,
            stream: &file,
            index: doc.loc.resource,
            type_id: doc.type_id,
            workspace: self.workspace.as_ref(),
            ws_status: self.ws_status.as_ref(),
            sides: &Default::default(),
            assets: &mut none,
            gpu: None,
            resources: None,
        };
        doc.hex = Some(source.data(doc.loc.resource));
    }

    /// Loads the opened resources of `stream` (all when `None`) again, e.g.
    /// after an edit, keeping the state of their views, and those that show
    /// resources of other streams as well (the textures of a model).
    pub(super) fn reload_docs(&mut self, stream: Option<usize>) {
        // Pinned Details panels are loaded when they are drawn next.
        self.docs_seen += 1;
        let matches = |doc: &ResourceDoc| {
            stream.is_none_or(|s| s == doc.loc.stream)
                || doc.views.iter().any(|(_, v)| v.depends_on_others())
        };
        if let Some(doc) = self.details.take_if(|d| matches(d)) {
            self.details = Some(self.reload_doc(doc));
        }
        let ids: Vec<u64> = self
            .docs
            .iter()
            .filter(|(_, d)| matches(d))
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            if let Some(doc) = self.docs.remove(&id) {
                let doc = self.reload_doc(doc);
                self.docs.insert(id, doc);
            }
        }
    }

    /// A doc outside of [`Self::reload_docs`] (a pinned Details panel) is
    /// brought up to date before it is drawn.
    pub(super) fn catch_up(&mut self, doc: &mut ResourceDoc) {
        if doc.stamp.seen != self.docs_seen {
            let old = std::mem::replace(doc, ResourceDoc::empty(doc.loc));
            *doc = self.reload_doc(old);
            doc.stamp.seen = self.docs_seen;
        }
    }

    /// Shows resource `resource` of the stream tab `tab` in the Details panel;
    /// `None` clears the selection.
    pub(super) fn select_resource(&mut self, tab: u64, resource: Option<usize>) {
        self.focus_stream = Some(tab);
        let Some(t) = self.streams.get_mut(&tab) else {
            return;
        };
        t.selected = resource;
        let stream = t.stream.as_ref().map(|s| s.game_index);
        let (Some(resource), Some(stream)) = (resource, stream) else {
            return;
        };
        let loc = Location { stream, resource };
        let previous = self.details.take();
        self.details = Some(self.load_doc(loc, previous));
        self.inspect = super::details::Focus::Resource;
    }

    /// Opens resource `loc` in a tab of its own.
    /// Opens a resource in its own tab (or shows the tab it has); returns
    /// the tab's id.
    pub(super) fn open_resource_tab(&mut self, loc: Location) -> u64 {
        let existing = self
            .docs
            .iter()
            .find(|(id, d)| d.loc == loc && self.live(**id))
            .map(|(&id, _)| id);
        if let Some(id) = existing {
            self.dock_ops.push(super::dock::DockOp::Focus(id));
            return id;
        }
        // Reuse the doc of the Details panel when it shows the same resource.
        let doc = match self.details.take() {
            Some(d) if d.loc == loc => {
                let copy = self.load_doc(loc, None);
                self.details = Some(d);
                copy
            }
            other => {
                self.details = other;
                self.load_doc(loc, None)
            }
        };
        let key = self.key_of(loc).map(|k| k.to_string()).unwrap_or_default();
        let id = self.new_pane_id();
        self.docs.insert(id, doc);
        self.dock_ops
            .push(super::dock::DockOp::Open(super::dock::Pane::Resource {
                id,
                key,
            }));
        id
    }

    /// Opens a stream or table of contents in the stream tab used last, or
    /// in a new tab.
    pub(super) fn open_file(&mut self, sel: FileSel, new_tab: bool) {
        let target = if new_tab {
            None
        } else {
            self.focus_stream
                .filter(|id| self.live(*id))
                .or_else(|| self.saved_stream_tab(sel))
        };
        let id = match target {
            Some(id) => {
                self.streams.entry(id).or_default();
                id
            }
            None => {
                let id = self.new_pane_id();
                self.streams.insert(id, super::StreamTab::default());
                self.dock_ops
                    .push(super::dock::DockOp::Open(super::dock::Pane::Stream {
                        id,
                        path: None,
                    }));
                id
            }
        };
        self.selected_file = Some(sel);
        self.show_file(id, sel);
        self.dock_ops.push(super::dock::DockOp::Focus(id));
    }

    /// A stream tab of the dock, preferably one that shows `sel` (from a
    /// saved layout, before it was first drawn).
    fn saved_stream_tab(&self, sel: FileSel) -> Option<u64> {
        let tree = self.dock.as_ref()?;
        let path = self.game.as_ref().and_then(|game| match sel {
            FileSel::Stream(i) => game.streams().get(i).map(|f| f.rel_path.clone()),
            FileSel::Toc(i) => game.tocs().get(i).map(|f| f.rel_path.clone()),
        });
        let streams: Vec<(u64, Option<String>)> = tree
            .tiles
            .tiles()
            .filter_map(|t| match t {
                egui_tiles::Tile::Pane(super::dock::Pane::Stream { id, path }) => {
                    Some((*id, path.clone()))
                }
                _ => None,
            })
            .collect();
        streams
            .iter()
            .find(|(_, p)| p.is_some() && *p == path)
            .or_else(|| streams.first())
            .map(|(id, _)| *id)
    }

    /// Shows `sel` in stream tab `id`.
    pub(super) fn show_file(&mut self, id: u64, sel: FileSel) {
        self.focus_stream = Some(id);
        let Some(game) = self.game.clone() else {
            return;
        };
        let Some(tab) = self.streams.get_mut(&id) else {
            return;
        };
        tab.restore = None;
        if tab.sel == Some(sel) && (tab.stream.is_some() || tab.toc.is_some()) {
            return;
        }
        tab.sel = Some(sel);
        tab.selected = None;
        tab.stream = None;
        tab.toc = None;
        match sel {
            FileSel::Stream(i) => match self.files.get(&game, i) {
                Ok(file) => {
                    let tab = self.streams.get_mut(&id).expect("checked above");
                    tab.stream = Some(OpenStream::new(i, &file, None));
                    self.mark_changed_rows();
                }
                Err(error) => {
                    let text = format!("{}: {error}", game.streams()[i].rel_path);
                    self.notify(super::Level::Error, text);
                }
            },
            FileSel::Toc(i) => {
                tab.toc = Some((i, game.load_toc(i).map_err(|e| e.to_string())));
            }
        }
        self.prune_files();
    }

    /// Closes stream files no tab shows any more.
    pub(super) fn prune_files(&mut self) {
        let mut used: Vec<usize> = self
            .streams
            .values()
            .filter_map(|t| t.stream.as_ref().map(|s| s.game_index))
            .collect();
        used.extend(self.details.iter().map(|d| d.loc.stream));
        used.extend(self.docs.values().map(|d| d.loc.stream));
        self.files.retain(|s| used.contains(&s));
    }

    /// Releases every open game file before the game files are replaced.
    pub(super) fn release_files(&mut self) {
        self.files.release();
        self.content.previews.release();
        for level in self.levels.values_mut() {
            level.release_files();
        }
    }

    /// The game files were replaced: open again what the tabs show.
    pub(super) fn files_changed(&mut self) {
        self.files_replaced(false);
    }

    /// `own`: the workspace wrote its edits into them, or took them out.
    pub(super) fn files_replaced(&mut self, own: bool) {
        self.files.resume();
        self.files_seen += 1;
        // They keep streams open.
        self.assets = None;
        self.content.files_changed();
        if let Some(game) = self.game.clone() {
            // The index reads the changed streams again.
            self.nav.refresh(game.clone());
            let ids: Vec<u64> = self.streams.keys().copied().collect();
            for id in ids {
                let Some(tab) = self.streams.get_mut(&id) else {
                    continue;
                };
                let Some(stream) = tab.stream.take() else {
                    continue;
                };
                match self.files.get(&game, stream.game_index) {
                    Ok(file) => {
                        let tab = self.streams.get_mut(&id).expect("checked above");
                        let open = OpenStream::new(stream.game_index, &file, stream.type_filter);
                        if tab
                            .selected
                            .is_some_and(|r| r >= file.layout().resources.len())
                        {
                            tab.selected = None;
                        }
                        tab.stream = Some(open);
                    }
                    Err(error) => {
                        self.notify(
                            super::Level::Error,
                            trf("docs.cannot_reopen", &[("error", &error)]),
                        );
                    }
                }
            }
        }
        for level in self.levels.values_mut() {
            level.game_files_changed(self.workspace.as_ref(), own);
        }
        for logic in self.logics.values_mut() {
            logic.files_changed();
        }
        self.mark_changed_rows();
        self.reload_docs(None);
    }
}

impl OpenStream {
    /// The resources of `file`, filtered by type.
    pub fn new(game_index: usize, file: &StreamFile, filter: Option<u32>) -> Self {
        let mut counts = std::collections::BTreeMap::new();
        for r in &file.layout().resources {
            *counts.entry(r.header.type_id).or_insert(0usize) += 1;
        }
        let mut types: Vec<_> = counts.into_iter().collect();
        types.sort_by_key(|t| std::cmp::Reverse(t.1));
        let mut stream = Self {
            game_index,
            rows: Vec::new(),
            type_filter: None,
            types,
            changed: Default::default(),
        };
        stream.set_filter(file, filter);
        stream
    }

    pub fn set_filter(&mut self, file: &StreamFile, filter: Option<u32>) {
        self.type_filter = filter;
        let resources = &file.layout().resources;
        self.rows = (0..resources.len())
            .filter(|&i| filter.is_none_or(|t| resources[i].header.type_id == t))
            .collect();
    }
}
