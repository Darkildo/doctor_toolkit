//! Details (stage 53): one inspector for what was selected last — an object
//! of a level (in the view or the Outliner) or a resource (in a list of
//! resources), as Unreal Engine's Details panel follows the selection.
//!
//! - **Object** ([`object`]): groups of properties — Transform, Model,
//!   Logic, Collision, Advanced (raw attributes, hashes, offsets) — that
//!   fold; edits are the workspace edits of the level ([`LevelAction`]), so
//!   Ctrl+Z takes them back.
//! - **Resource** ([`resource`]): the resource's header, references and
//!   views, as the Details panel showed up to stage 52.
//! - **Document** ([`document`], stage 56): what is selected in an asset
//!   editor — a node of a graph, a line of a dialogue, a part of a model, a
//!   movie — with the resource's header and references folded under it.
//!   The editors leave their own side column out while Details is open.
//!
//! **Pin** keeps a Details panel on what it shows while the selection moves
//! on. View → "Another Details panel" opens one more ([`Pane::DetailsCopy`]),
//! which starts pinned to what the first one shows: two objects side by
//! side.
//!
//! [`LevelAction`]: crate::level_view::LevelAction
//! [`Pane::DetailsCopy`]: super::dock::Pane::DetailsCopy

mod document;
mod object;
mod resource;
#[cfg(test)]
pub(super) mod tests;

use std::collections::HashMap;

use doctor_toolkit::level::Location;
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit_mods::i18n::tr;
use egui::RichText;

use super::BrowserApp;
use super::docs::ResourceDoc;
use super::theme;
use crate::level_view::{LevelView, ObjRef};
pub use object::ObjectState;

/// What was selected last: Details follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    Nothing,
    /// The primary selected object of a level view.
    Level(u64),
    /// The resource selected in a list (the Files panel, a stream tab, a
    /// search).
    Resource,
    /// The selection of an asset editor (stage 56).
    Document(DocRef),
}

/// An asset editor: a tab with an id (a resource, a logic graph) or one of
/// the editors there is one of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocRef {
    Tab(u64),
    Script,
    Movies,
}

impl DocRef {
    /// The editor of a pane, if it is one.
    pub fn of(pane: &super::dock::Pane) -> Option<Self> {
        use super::dock::Pane;
        match pane {
            Pane::Resource { id, .. } | Pane::Logic { id, .. } => Some(Self::Tab(*id)),
            Pane::Script => Some(Self::Script),
            Pane::Movies => Some(Self::Movies),
            _ => None,
        }
    }
}

/// What a pinned Details panel keeps showing.
pub enum Pinned {
    Object {
        level: u64,
        group: Location,
        /// The object: its place in the group changes when one before it is
        /// added or removed.
        guid: Guid,
    },
    Resource(Box<ResourceDoc>),
    Document(DocRef),
}

/// One Details panel.
#[derive(Default)]
pub struct Inspector {
    pub pinned: Option<Pinned>,
    pub object: ObjectState,
}

/// Every Details panel: the main one, more copies, and the ones inside the
/// tabs of wizards (by level view).
#[derive(Default)]
pub struct Inspectors {
    pub main: Inspector,
    pub copies: HashMap<u64, Inspector>,
    pub embedded: HashMap<u64, Inspector>,
}

impl Inspectors {
    /// Another game or workspace is opened: objects and editors that were
    /// pinned are not in it, and resources are of the other game.
    pub fn forget(&mut self, other_game: bool) {
        for inspector in std::iter::once(&mut self.main)
            .chain(self.copies.values_mut())
            .chain(self.embedded.values_mut())
        {
            let keep = matches!(&inspector.pinned, Some(Pinned::Resource(_))) && !other_game;
            let pinned = inspector.pinned.take().filter(|_| keep);
            *inspector = Inspector {
                pinned,
                ..Inspector::default()
            };
        }
    }
}

/// What a Details panel shows this frame.
#[derive(Debug, Clone, Copy)]
pub(super) enum Shown {
    Object(u64, crate::level_view::ObjRef),
    /// A level is followed but nothing of it is selected.
    NoObject(u64),
    /// The resource of the Details selection (`self.details`).
    Resource,
    /// The selection of an asset editor.
    Document(DocRef),
    /// The camera or an actor of the cut-scene over a level (stage 62).
    Cutscene(u64),
    Pinned,
    Nothing,
}

fn find_guid(level: &LevelView, group: Location, guid: Guid) -> Option<ObjRef> {
    (0..)
        .map_while(|object| level.find(group, object))
        .find(|&r| level.object(r).is_some_and(|o| o.guid == guid))
}

impl BrowserApp {
    /// The Details panel; `copy` is the pane id of another one.
    pub(super) fn details_pane(&mut self, ui: &mut egui::Ui, copy: Option<u64>) {
        let inspector = match copy {
            None => std::mem::take(&mut self.inspectors.main),
            Some(id) => self.inspectors.copies.remove(&id).unwrap_or_default(),
        };
        self.holding(
            inspector,
            |app, inspector| app.inspector_ui(ui, inspector, None, copy.unwrap_or(0)),
            |app, inspector| match copy {
                None => app.inspectors.main = inspector,
                Some(id) => {
                    app.inspectors.copies.insert(id, inspector);
                }
            },
        );
    }

    /// Details of level view `level` inside a wizard's tab.
    pub(super) fn embedded_details(&mut self, ui: &mut egui::Ui, level: u64) {
        let mut inspector = self.inspectors.embedded.remove(&level).unwrap_or_default();
        self.inspector_ui(ui, &mut inspector, Some(level), level);
        self.inspectors.embedded.insert(level, inspector);
    }

    /// Opens another Details panel, pinned to what the main one shows.
    pub(super) fn new_details(&mut self) {
        let id = self.new_pane_id();
        let main = std::mem::take(&mut self.inspectors.main);
        let shown = self.shown(&main, None);
        let pinned = self.pin_target(shown, main.pinned.as_ref());
        self.inspectors.main = main;
        self.inspectors.copies.insert(
            id,
            Inspector {
                pinned,
                ..Inspector::default()
            },
        );
        self.dock_ops.push(super::dock::DockOp::ShowPanel(
            super::dock::Pane::DetailsCopy { id },
        ));
    }

    /// What an inspector shows now.
    pub(super) fn shown(&self, inspector: &Inspector, level: Option<u64>) -> Shown {
        match &inspector.pinned {
            Some(Pinned::Resource(_)) => return Shown::Pinned,
            Some(Pinned::Document(doc)) => {
                return if self.has_document(*doc) {
                    Shown::Document(*doc)
                } else {
                    Shown::Nothing
                };
            }
            Some(Pinned::Object { level, group, guid }) => {
                let found = self
                    .levels
                    .get(level)
                    .and_then(|l| find_guid(l, *group, *guid));
                return match found {
                    Some(r) => Shown::Object(*level, r),
                    None => Shown::NoObject(*level),
                };
            }
            None => {}
        }
        let of_level = |id: u64| match self.levels.get(&id) {
            Some(l) if l.cine_selected().is_some() && l.primary().is_none() => Shown::Cutscene(id),
            Some(l) if l.primary().is_some() => Shown::Object(id, l.primary().expect("some")),
            _ => Shown::NoObject(id),
        };
        if let Some(id) = level {
            return of_level(id);
        }
        match self.inspect {
            Focus::Level(id) if self.levels.contains_key(&id) => of_level(id),
            Focus::Resource if self.details.is_some() => Shown::Resource,
            Focus::Document(doc) if self.has_document(doc) => Shown::Document(doc),
            _ if self.details.is_some() => Shown::Resource,
            _ => match self.panel_level {
                Some(id) => of_level(id),
                None => Shown::Nothing,
            },
        }
    }

    /// What Pin would keep: the object or resource shown now (`pinned`:
    /// what the panel keeps already).
    fn pin_target(&mut self, shown: Shown, pinned: Option<&Pinned>) -> Option<Pinned> {
        match shown {
            Shown::Object(id, r) => {
                let level = self.levels.get(&id)?;
                Some(Pinned::Object {
                    level: id,
                    group: level.location_of(r)?.0,
                    guid: level.object(r)?.guid,
                })
            }
            Shown::Resource => {
                let loc = self.details.as_ref()?.loc;
                Some(Pinned::Resource(Box::new(self.load_doc(loc, None))))
            }
            Shown::Document(doc) => Some(Pinned::Document(doc)),
            Shown::Pinned => match pinned {
                Some(Pinned::Resource(doc)) => {
                    Some(Pinned::Resource(Box::new(self.load_doc(doc.loc, None))))
                }
                Some(Pinned::Object { level, group, guid }) => Some(Pinned::Object {
                    level: *level,
                    group: *group,
                    guid: *guid,
                }),
                Some(Pinned::Document(doc)) => Some(Pinned::Document(*doc)),
                None => None,
            },
            Shown::NoObject(_) | Shown::Cutscene(_) | Shown::Nothing => None,
        }
    }

    fn inspector_ui(
        &mut self,
        ui: &mut egui::Ui,
        inspector: &mut Inspector,
        level: Option<u64>,
        salt: u64,
    ) {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        let shown = self.shown(inspector, level);
        // The bar: Pin.
        let pinned = inspector.pinned.is_some();
        let can_pin = pinned
            || matches!(
                shown,
                Shown::Object(..) | Shown::Resource | Shown::Document(_)
            );
        let clicked = ui
            .horizontal(|ui| {
                let response = ui
                    .add_enabled_ui(can_pin, |ui| {
                        theme::tool_button(
                            ui,
                            Some(theme::Icon::Pin),
                            tr("details.pin"),
                            pinned,
                            theme::Tone::Flat,
                        )
                    })
                    .inner
                    .on_hover_text(tr("details.pin_hint"));
                if pinned {
                    ui.label(RichText::new(tr("details.pinned")).weak().small());
                }
                response.clicked()
            })
            .inner;
        if clicked {
            inspector.pinned = match inspector.pinned.take() {
                Some(Pinned::Resource(doc)) => {
                    // Unsaved edits wait for the next visit of the resource.
                    self.park(*doc);
                    None
                }
                Some(_) => None,
                None => self.pin_target(shown, None),
            };
        }
        ui.separator();
        let shown = self.shown(inspector, level);
        egui::ScrollArea::vertical()
            .id_salt(("details-scroll", salt))
            .auto_shrink(false)
            .show(ui, |ui| match shown {
                Shown::Object(id, r) => {
                    let actions = self.object_details(ui, &mut inspector.object, id, r);
                    for action in actions {
                        self.level_action(id, action);
                    }
                }
                Shown::NoObject(id) => {
                    ui.add_space(6.0);
                    let loaded = self.levels.get(&id).is_some_and(|l| l.loaded());
                    let text = if loaded {
                        tr("details.select_object")
                    } else {
                        tr("level.details_load_first")
                    };
                    ui.label(RichText::new(text).weak());
                }
                Shown::Resource => self.resource_details(ui),
                Shown::Document(doc) => self.document_details(ui, doc),
                Shown::Cutscene(id) => self.cutscene_details(ui, id),
                Shown::Pinned => {
                    if let Some(Pinned::Resource(doc)) = &mut inspector.pinned {
                        self.pinned_resource_details(ui, doc);
                    }
                }
                Shown::Nothing => {
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("details.select")).weak());
                }
            });
    }
}
