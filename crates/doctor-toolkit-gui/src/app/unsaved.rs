//! What is typed into the editor and not recorded yet, and the question
//! about it — Save, Don't save, Cancel — before something takes it away: a
//! tab is closed, another game or project is opened, the editor quits.
//!
//! [`BrowserApp::unsaved_documents`] is the one list of it. A new kind of
//! editor with a draft of its own joins the list, [`BrowserApp::save_document`]
//! and [`BrowserApp::discard_document`]; every way out asks through
//! [`BrowserApp::leave`].

use std::path::PathBuf;

use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::workspace::ResourceKey;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;
use egui_tiles::TileId;

use super::details::Pinned;
use super::dock::Pane;
use super::docs::ResourceDoc;
use super::{BrowserApp, Level};

/// Where unsaved edits are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DraftOf {
    /// A resource tab, by its id.
    Tab(u64),
    /// The resource of the Details panel.
    Details,
    /// The resource pinned in the Details panel, or in another one.
    Pinned(Option<u64>),
    /// The resource pinned in the Details of a wizard's level view.
    Embedded(u64),
    /// Edits of a resource that is not shown ([`super::docs::Parked`]).
    Parked(ResourceKey),
    /// The graph of the script editor.
    Script,
}

/// Unsaved edits: where they are and what to call them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unsaved {
    pub of: DraftOf,
    pub title: String,
}

/// What takes unsaved edits away.
pub(super) enum Leave {
    CloseTabs(Vec<TileId>),
    Quit,
    OpenGame(PathBuf),
    /// A game was read; edits were typed while it was.
    GameRead(Box<(GameInstance, ResourceIndex)>),
    OpenDocument(PathBuf),
    CloseDocument,
    NewDocument {
        dir: PathBuf,
        from_workspace: bool,
    },
}

/// The question on the screen.
pub(super) struct Question {
    to: Leave,
    /// Why Save did not finish.
    errors: Vec<String>,
}

impl BrowserApp {
    /// Everything that is typed in and not recorded in the workspace (or,
    /// for a script, not saved to its file).
    pub(crate) fn unsaved_documents(&self) -> Vec<Unsaved> {
        let mut out = Vec::new();
        let mut add = |of: DraftOf, doc: &ResourceDoc| {
            if doc.has_unsaved_edits() {
                let title = self.doc_title(doc);
                out.push(Unsaved { of, title });
            }
        };
        let mut tabs: Vec<_> = self.docs.iter().collect();
        tabs.sort_by_key(|(id, _)| **id);
        for (&id, doc) in tabs {
            add(DraftOf::Tab(id), doc);
        }
        if let Some(doc) = &self.details {
            add(DraftOf::Details, doc);
        }
        if let Some(Pinned::Resource(doc)) = &self.inspectors.main.pinned {
            add(DraftOf::Pinned(None), doc);
        }
        let mut more: Vec<_> = (self.inspectors.copies.iter())
            .map(|(&id, inspector)| (DraftOf::Pinned(Some(id)), id, inspector))
            .chain(
                (self.inspectors.embedded.iter())
                    .map(|(&id, inspector)| (DraftOf::Embedded(id), id, inspector)),
            )
            .collect();
        more.sort_by_key(|(_, id, _)| *id);
        for (of, _, inspector) in more {
            if let Some(Pinned::Resource(doc)) = &inspector.pinned {
                add(of, doc);
            }
        }
        out.extend(self.parked.iter().map(|p| Unsaved {
            of: DraftOf::Parked(p.key.clone()),
            title: p.title.clone(),
        }));
        if self.script_editor.has_unsaved_edits() {
            out.push(Unsaved {
                of: DraftOf::Script,
                title: tr("script.title").to_owned(),
            });
        }
        out
    }

    fn draft_mut(&mut self, of: &DraftOf) -> Option<&mut ResourceDoc> {
        let pinned = match of {
            DraftOf::Tab(id) => return self.docs.get_mut(id),
            DraftOf::Details => return self.details.as_mut(),
            DraftOf::Pinned(None) => &mut self.inspectors.main,
            DraftOf::Pinned(Some(id)) => self.inspectors.copies.get_mut(id)?,
            DraftOf::Embedded(id) => self.inspectors.embedded.get_mut(id)?,
            DraftOf::Parked(_) | DraftOf::Script => return None,
        };
        match &mut pinned.pinned {
            Some(Pinned::Resource(doc)) => Some(doc),
            _ => None,
        }
    }

    /// Runs `work` on the document; `None` when it is not there.
    fn with_draft<T>(
        &mut self,
        of: &DraftOf,
        work: impl FnOnce(&mut Self, &mut ResourceDoc) -> T,
    ) -> Option<T> {
        let slot = self.draft_mut(of)?;
        let loc = slot.loc;
        let mut doc = std::mem::replace(slot, ResourceDoc::empty(loc));
        let result = work(self, &mut doc);
        if let Some(slot) = self.draft_mut(of) {
            *slot = doc;
        }
        Some(result)
    }

    /// Records the unsaved edits of `of`; the error says why they are still
    /// unsaved.
    pub(crate) fn save_document(&mut self, of: &DraftOf) -> Result<(), String> {
        match of {
            DraftOf::Script => return self.save_script_graph(),
            DraftOf::Parked(key) => {
                // The resource takes its edits back, then is recorded.
                let loc = self
                    .locate_key(&key.to_string())
                    .ok_or_else(|| trf("docs.gone", &[("key", key)]))?;
                let doc = self.load_doc(loc, None);
                let id = self.new_pane_id();
                self.docs.insert(id, doc);
                let result = self.save_document(&DraftOf::Tab(id));
                if let Some(doc) = self.docs.remove(&id)
                    && result.is_err()
                {
                    self.park(doc);
                }
                return result;
            }
            _ => {}
        }
        // A pinned panel is loaded when it is drawn.
        let prepared = self.with_draft(of, |app, doc| {
            app.catch_up(doc);
            if doc.conflict.is_some() {
                return Err(tr("draft.choose").to_owned());
            }
            let mut actions = Vec::new();
            for (_, view) in &mut doc.views {
                if view.has_unsaved_edits() {
                    actions.extend(view.save_draft()?);
                }
            }
            Ok(actions)
        });
        let Some(actions) = prepared.transpose()? else {
            return Ok(());
        };
        let errors = self.errors;
        for action in actions {
            let Some(loc) = self.draft_mut(of).map(|d| d.loc) else {
                break;
            };
            self.view_action(loc, action);
            if self.errors != errors {
                return Err(self.status.clone());
            }
        }
        Ok(())
    }

    /// Gives up the unsaved edits of `of`.
    pub(crate) fn discard_document(&mut self, of: &DraftOf) {
        match of {
            DraftOf::Parked(key) => self.parked.retain(|p| p.key != *key),
            // The graph stays in the editor: its tab is closed over it.
            DraftOf::Script => {}
            of => {
                self.with_draft(of, |app, doc| app.discard_edits(doc));
            }
        }
    }

    /// Saves the graph of the script editor to its file; asks for one when it
    /// has none.
    fn save_script_graph(&mut self) -> Result<(), String> {
        if self.script_editor.save() {
            Ok(())
        } else {
            Err(tr("unsaved.script_not_saved").to_owned())
        }
    }

    /// File → Save: records what is typed in, in every document. Returns
    /// what could not be recorded, one line each.
    pub(super) fn save_documents(&mut self) -> Vec<String> {
        // The script editor saves to a file it asks for: with its own button.
        let list = self.unsaved_documents();
        self.save_all_of(list.into_iter().filter(|u| u.of != DraftOf::Script))
    }

    fn save_all_of(&mut self, list: impl Iterator<Item = Unsaved>) -> Vec<String> {
        let mut errors = Vec::new();
        for unsaved in list {
            if let Err(error) = self.save_document(&unsaved.of) {
                errors.push(format!("{}: {error}", unsaved.title));
            }
        }
        errors
    }

    /// The unsaved edits that `to` would take away.
    fn unsaved_before(&self, to: &Leave) -> Vec<Unsaved> {
        let mut list = self.unsaved_documents();
        match to {
            Leave::Quit => {}
            Leave::CloseTabs(tiles) => {
                let closed: Vec<DraftOf> = tiles
                    .iter()
                    .filter_map(|&t| {
                        self.dock
                            .as_ref()
                            .and_then(|tree| super::dock::pane(tree, t))
                    })
                    .filter_map(|pane| match pane {
                        Pane::Resource { id, .. } => Some(DraftOf::Tab(*id)),
                        Pane::DetailsCopy { id } => Some(DraftOf::Pinned(Some(*id))),
                        Pane::Wizard { id, .. } => {
                            self.wizards.level_of_tab(*id).map(DraftOf::Embedded)
                        }
                        Pane::Script => Some(DraftOf::Script),
                        _ => None,
                    })
                    .collect();
                list.retain(|u| closed.contains(&u.of));
            }
            // A script is a file: it stays open.
            _ => list.retain(|u| u.of != DraftOf::Script),
        }
        list
    }

    /// Does `to`, after the user decided about the unsaved edits it takes
    /// away.
    pub(super) fn leave(&mut self, to: Leave, ctx: &egui::Context) {
        if self.unsaved_before(&to).is_empty() {
            self.go(to, ctx);
        } else {
            self.question = Some(Question {
                to,
                errors: Vec::new(),
            });
            ctx.request_repaint();
        }
    }

    /// Closes tabs: the ones without unsaved edits at once, the others when
    /// the user has answered.
    pub(super) fn close_tabs(&mut self, mut tiles: Vec<TileId>) {
        let ask: Vec<TileId> = tiles
            .extract_if(.., |t| {
                !self.unsaved_before(&Leave::CloseTabs(vec![*t])).is_empty()
            })
            .collect();
        self.close_tabs_now(tiles);
        if !ask.is_empty() {
            self.question = Some(Question {
                to: Leave::CloseTabs(ask),
                errors: Vec::new(),
            });
        }
    }

    fn close_tabs_now(&mut self, tiles: Vec<TileId>) {
        if let Some(tree) = &mut self.dock {
            for tile in tiles {
                super::dock::close(tree, tile);
            }
        }
    }

    fn go(&mut self, to: Leave, ctx: &egui::Context) {
        match to {
            Leave::CloseTabs(tiles) => {
                self.close_tabs_now(tiles);
                self.forget_closed_tabs();
            }
            Leave::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Leave::OpenGame(dir) => self.open_game_now(dir, ctx),
            Leave::GameRead(read) => {
                let (game, index) = *read;
                self.game_opened(game, index, ctx);
            }
            Leave::OpenDocument(dir) => self.open_document_now(dir, ctx),
            Leave::CloseDocument => self.close_document_now(ctx),
            Leave::NewDocument {
                dir,
                from_workspace,
            } => {
                if let Err(error) = self.new_document(&dir, from_workspace, ctx) {
                    self.notify(
                        Level::Error,
                        trf("document.cannot_make", &[("error", &error)]),
                    );
                }
            }
        }
    }

    /// The window is asked to close (its button, the system): waits for the
    /// answer when something is unsaved. A run without input just ends.
    pub(super) fn guard_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested())
            || self.quitting
            || self.capture.is_some()
            || self.selftest.is_some()
            || self.unsaved_documents().is_empty()
        {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        self.leave(Leave::Quit, ctx);
    }

    /// Save, Don't save or Cancel.
    pub(super) fn unsaved_window(&mut self, ctx: &egui::Context) {
        let Some(question) = &self.question else {
            return;
        };
        let list = self.unsaved_before(&question.to);
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(tr("unsaved.title"));
            ui.add_space(4.0);
            ui.label(match question.to {
                Leave::CloseTabs(_) => tr("unsaved.close_tab"),
                Leave::Quit => tr("unsaved.quit"),
                Leave::OpenGame(_) | Leave::GameRead(_) => tr("unsaved.game"),
                _ => tr("unsaved.project"),
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for unsaved in &list {
                        ui.label(format!("• {}", unsaved.title));
                    }
                    for error in &question.errors {
                        ui.colored_label(crate::changes_view::CONFLICT, error);
                    }
                });
            if !question.errors.is_empty() {
                ui.label(RichText::new(tr("unsaved.failed_hint")).weak());
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .button(RichText::new(tr("unsaved.save")).strong())
                    .on_hover_text(tr("unsaved.save_hint"))
                    .clicked()
                {
                    answer = Some(Answer::Save);
                }
                if ui
                    .button(tr("unsaved.discard"))
                    .on_hover_text(tr("unsaved.discard_hint"))
                    .clicked()
                {
                    answer = Some(Answer::Discard);
                }
                if ui.button(tr("unsaved.cancel")).clicked() {
                    answer = Some(Answer::Cancel);
                }
            });
        });
        if answer.is_none() && modal.should_close() {
            answer = Some(Answer::Cancel);
        }
        if let Some(answer) = answer {
            self.answer_unsaved(answer, ctx);
        }
    }

    /// What the user answered to the question.
    pub(super) fn answer_unsaved(&mut self, answer: Answer, ctx: &egui::Context) {
        let Some(mut question) = self.question.take() else {
            return;
        };
        let list = self.unsaved_before(&question.to);
        match answer {
            Answer::Cancel => {
                if matches!(question.to, Leave::GameRead(_)) {
                    self.pending_document = None;
                }
                return;
            }
            Answer::Discard => {
                for unsaved in &list {
                    self.discard_document(&unsaved.of);
                }
            }
            Answer::Save => {
                question.errors = self.save_all_of(list.into_iter());
                if !question.errors.is_empty() {
                    self.question = Some(question);
                    return;
                }
            }
        }
        self.go(question.to, ctx);
    }

    /// Whether the question is on the screen.
    #[cfg(test)]
    pub(super) fn asks_about_unsaved(&self) -> bool {
        self.question.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Save,
    Discard,
    Cancel,
}
