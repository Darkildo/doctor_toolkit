//! One draft of a resource: what is typed into it and not recorded yet is
//! in one place only, however many tabs and Details panels show the
//! resource.
//!
//! The draft is the view that holds it ([`crate::views`]). A place about to
//! draw the resource takes that view from the place that has it and gives
//! its own, unedited one for it ([`BrowserApp::gather_draft`]), so all of
//! them show the same edits and any of them goes on with them. A place that
//! goes away leaves the draft to another one that shows the resource, or it
//! is parked ([`BrowserApp::park`]).

use doctor_toolkit::workspace::ResourceKey;

use super::BrowserApp;
use super::details::{Inspector, Pinned};
use super::dock::Pane;
use super::docs::ResourceDoc;
use super::unsaved::DraftOf;

/// The resource an inspector is pinned to.
fn pinned(inspector: &mut Inspector) -> Option<&mut ResourceDoc> {
    match &mut inspector.pinned {
        Some(Pinned::Resource(doc)) => Some(doc),
        _ => None,
    }
}

/// Moves the unsaved edits of `from` to `to`, two docs of one resource; the
/// views of `to` go back for them. Where both were edited, each keeps its
/// own.
fn move_draft(from: &mut ResourceDoc, to: &mut ResourceDoc) {
    let mut moved = false;
    for (name, view) in &mut from.views {
        if !view.has_unsaved_edits() {
            continue;
        }
        let same = to.views.iter_mut().find(|(n, _)| n == name);
        if let Some((_, own)) = same.filter(|(_, v)| !v.has_unsaved_edits()) {
            if !view.transfer_draft(own.as_mut()) {
                std::mem::swap(view, own);
            }
            moved = true;
        }
    }
    if moved && let Some(conflict) = from.conflict.take() {
        to.conflict.get_or_insert_default().add(conflict);
    }
}

impl BrowserApp {
    /// Every place that has resource `key` open, in the order of
    /// [`BrowserApp::unsaved_documents`]. One that is being drawn is taken
    /// out of its place and is not among them.
    fn places_of(&self, key: &ResourceKey) -> Vec<DraftOf> {
        let shows = |doc: &ResourceDoc| doc.key.as_ref() == Some(key);
        let pins = |inspector: &Inspector| matches!(&inspector.pinned, Some(Pinned::Resource(doc)) if shows(doc));
        let mut tabs: Vec<u64> = (self.docs.iter())
            .filter(|(_, d)| shows(d))
            .map(|(&id, _)| id)
            .collect();
        tabs.sort_unstable();
        let mut out: Vec<DraftOf> = tabs.into_iter().map(DraftOf::Tab).collect();
        if self.details.as_ref().is_some_and(shows) {
            out.push(DraftOf::Details);
        }
        if pins(&self.inspectors.main) {
            out.push(DraftOf::Pinned(None));
        }
        for (&id, inspector) in &self.inspectors.copies {
            if pins(inspector) {
                out.push(DraftOf::Pinned(Some(id)));
            }
        }
        for (&id, inspector) in &self.inspectors.embedded {
            if pins(inspector) {
                out.push(DraftOf::Embedded(id));
            }
        }
        out
    }

    /// `doc` is about to be shown, saved or given up: it takes the unsaved
    /// edits of its resource from wherever they are.
    pub(super) fn gather_draft(&mut self, doc: &mut ResourceDoc) {
        let Some(key) = doc.key.clone() else { return };
        for of in self.places_of(&key) {
            let edited = (self.draft_mut(&of)).is_some_and(|other| other.has_unsaved_edits());
            if !edited {
                continue;
            }
            // A pinned panel is brought up to date when it is drawn; its
            // edits meet what was recorded since before they are moved.
            if matches!(of, DraftOf::Pinned(_) | DraftOf::Embedded(_)) {
                self.with_draft(&of, |app, other| app.catch_up(other));
            }
            if let Some(other) = self.draft_mut(&of)
                && other.key.as_ref() == Some(&key)
            {
                move_draft(other, doc);
            }
        }
    }

    /// `doc` goes away: another place that shows the resource takes its
    /// unsaved edits. Returns whether all of them have a place now.
    pub(super) fn hand_over_draft(&mut self, doc: &mut ResourceDoc) -> bool {
        let places = doc.key.as_ref().map(|key| self.places_of(key));
        for of in places.unwrap_or_default() {
            if !doc.has_unsaved_edits() {
                break;
            }
            if let Some(other) = self.draft_mut(&of) {
                move_draft(doc, other);
            }
        }
        !doc.has_unsaved_edits()
    }

    /// Whether the resource of the place `of` stays on the screen when the
    /// places `closed` are gone: its unsaved edits stay with it.
    pub(super) fn draft_outlives(&self, of: &DraftOf, closed: &[DraftOf]) -> bool {
        let Some(key) = self.draft(of).and_then(|doc| doc.key.as_ref()) else {
            return false;
        };
        let docked = |pane: &Pane| {
            (self.dock.as_ref())
                .is_some_and(|tree| super::dock::find(tree, |p| p == pane).is_some())
                || self.drawers.contains(pane)
        };
        self.places_of(key).iter().any(|place| {
            let shown = match place {
                DraftOf::Details | DraftOf::Pinned(None) => docked(&Pane::Details),
                _ => true,
            };
            shown && !closed.contains(place)
        })
    }

    /// The tabs and panels in `ids` stay, the others were closed.
    pub(super) fn forget_docs(&mut self, stays: impl Fn(u64) -> bool) {
        let mut gone: Vec<ResourceDoc> = (self.docs)
            .extract_if(|&id, _| !stays(id))
            .map(|(_, doc)| doc)
            .collect();
        let levels = &self.levels;
        let copies = (self.inspectors.copies).extract_if(|&id, _| !stays(id));
        let embedded = (self.inspectors.embedded).extract_if(|id, _| !levels.contains_key(id));
        for (_, mut inspector) in copies.chain(embedded) {
            if let Some(doc) = pinned(&mut inspector) {
                let loc = doc.loc;
                gone.push(std::mem::replace(doc, ResourceDoc::empty(loc)));
            }
        }
        // What the user gave up is not in them any more.
        for doc in gone {
            self.park(doc);
        }
    }
}
