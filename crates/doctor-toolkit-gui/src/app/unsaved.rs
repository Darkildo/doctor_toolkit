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
    /// The test profiles of the project, edited in their window. Only
    /// leaving the project takes them away; their window asks by itself.
    Profiles,
    FamilyTree,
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
    BuildLogic(
        std::sync::Arc<doctor_toolkit::project::logic::Review>,
        Option<PathBuf>,
    ),
    OpenExample(PathBuf, crate::nav::Location),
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
        // The edits of one resource are one document, also when two of its
        // views have them in two places.
        let mut seen: Vec<ResourceKey> = Vec::new();
        let mut add = |of: DraftOf, doc: &ResourceDoc| {
            if !doc.has_unsaved_edits() {
                return;
            }
            if let Some(key) = &doc.key {
                if seen.contains(key) {
                    return;
                }
                seen.push(key.clone());
            }
            let title = self.doc_title(doc);
            out.push(Unsaved { of, title });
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
        if self.family_tree.dirty() {
            out.push(Unsaved {
                of: DraftOf::FamilyTree,
                title: tr("cmd.family_tree").to_owned(),
            });
        }
        if self.script_editor.has_unsaved_edits() {
            out.push(Unsaved {
                of: DraftOf::Script,
                title: format!(
                    "{} · {}",
                    tr("script.title"),
                    self.script_editor.graph().name
                ),
            });
        }
        out
    }

    pub(super) fn draft(&self, of: &DraftOf) -> Option<&ResourceDoc> {
        let pinned = match of {
            DraftOf::Tab(id) => return self.docs.get(id),
            DraftOf::Details => return self.details.as_ref(),
            DraftOf::Pinned(None) => &self.inspectors.main,
            DraftOf::Pinned(Some(id)) => self.inspectors.copies.get(id)?,
            DraftOf::Embedded(id) => self.inspectors.embedded.get(id)?,
            DraftOf::Parked(_) | DraftOf::Script | DraftOf::FamilyTree | DraftOf::Profiles => {
                return None;
            }
        };
        match &pinned.pinned {
            Some(Pinned::Resource(doc)) => Some(doc),
            _ => None,
        }
    }

    pub(super) fn draft_mut(&mut self, of: &DraftOf) -> Option<&mut ResourceDoc> {
        let pinned = match of {
            DraftOf::Tab(id) => return self.docs.get_mut(id),
            DraftOf::Details => return self.details.as_mut(),
            DraftOf::Pinned(None) => &mut self.inspectors.main,
            DraftOf::Pinned(Some(id)) => self.inspectors.copies.get_mut(id)?,
            DraftOf::Embedded(id) => self.inspectors.embedded.get_mut(id)?,
            DraftOf::Parked(_) | DraftOf::Script | DraftOf::FamilyTree | DraftOf::Profiles => {
                return None;
            }
        };
        match &mut pinned.pinned {
            Some(Pinned::Resource(doc)) => Some(doc),
            _ => None,
        }
    }

    /// Runs `work` on the document; `None` when it is not there.
    pub(super) fn with_draft<T>(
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
            DraftOf::Profiles => return self.save_profiles(),
            DraftOf::FamilyTree => return self.family_tree.export(),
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
            app.gather_draft(doc);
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
            DraftOf::Script => self.script_editor.discard_draft(),
            DraftOf::Profiles => self.play.discard_profiles(),
            DraftOf::FamilyTree => self.family_tree.discard(),
            of => {
                self.with_draft(of, |app, doc| {
                    app.gather_draft(doc);
                    app.discard_edits(doc);
                });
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

    /// Resolve the target again on execution: the current view may have
    /// handed its edits to a different representation since the last frame.
    pub(super) fn active_unsaved(&self) -> Option<Unsaved> {
        use super::details::{DocRef, Focus};
        let primary = || match self.inspect {
            Focus::Document(DocRef::Tab(id)) => Some(DraftOf::Tab(id)),
            Focus::Document(DocRef::Script) => Some(DraftOf::Script),
            Focus::Resource => Some(DraftOf::Details),
            _ => None,
        };
        let explicit = self.save_inspector.as_ref().filter(|p| self.panel_shown(p));
        let of = match explicit {
            Some(Pane::DetailsCopy { id }) => DraftOf::Pinned(Some(*id)),
            Some(Pane::Details) if self.inspectors.main.pinned.is_some() => DraftOf::Pinned(None),
            Some(Pane::Details) => primary()?,
            _ => match self.front_document() {
                Some(Pane::Resource { id, .. }) => DraftOf::Tab(id),
                Some(Pane::Script) => DraftOf::Script,
                Some(Pane::Wizard { id, .. }) => DraftOf::Embedded(self.wizards.level_of_tab(id)?),
                Some(
                    Pane::Stream { .. }
                    | Pane::Index
                    | Pane::Search { .. }
                    | Pane::ContentBrowser
                    | Pane::ContentExtra { .. },
                )
                | None => primary()?,
                _ => return None,
            },
        };
        let key = self.draft(&of).and_then(|d| d.key.as_ref());
        self.unsaved_documents().into_iter().find(|u| {
            u.of == of || key.is_some() && self.draft(&u.of).and_then(|d| d.key.as_ref()) == key
        })
    }

    pub(super) fn save_active(&mut self) {
        let Some(active) = self.active_unsaved() else {
            return;
        };
        self.windows.save_errors.clear();
        match self.save_document(&active.of) {
            Ok(()) => self.notify(
                Level::Info,
                trf("ux.saved_name", &[("name", &active.title)]),
            ),
            Err(error) => {
                let text = format!("{}: {error}", active.title);
                self.windows.save_errors.push(text.clone());
                self.notify(Level::Warning, text);
            }
        }
    }

    /// File → Save all: records what is typed in, in every document. Returns
    /// what could not be recorded, one line each.
    pub(super) fn save_documents(&mut self) -> Vec<String> {
        self.save_all_of(self.unsaved_documents().into_iter())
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

    /// The document a tab of the dock can have unsaved edits of.
    fn draft_of_tile(&self, tile: TileId) -> Option<DraftOf> {
        match super::dock::pane(self.dock.as_ref()?, tile)? {
            Pane::Resource { id, .. } => Some(DraftOf::Tab(*id)),
            Pane::DetailsCopy { id } => Some(DraftOf::Pinned(Some(*id))),
            Pane::Wizard { id, .. } => self.wizards.level_of_tab(*id).map(DraftOf::Embedded),
            Pane::Script => Some(DraftOf::Script),
            _ => None,
        }
    }

    /// The unsaved edits that `to` would take away.
    fn unsaved_before(&self, to: &Leave) -> Vec<Unsaved> {
        let mut list = self.unsaved_documents();
        match to {
            Leave::Quit => {}
            Leave::BuildLogic(review, _) => {
                list.retain(|u| {
                    let key = match &u.of {
                        DraftOf::Parked(key) => Some(key),
                        _ => self.draft(&u.of).and_then(|d| d.key.as_ref()),
                    };
                    key.is_some_and(|k| {
                        review
                            .entries()
                            .iter()
                            .any(|e| review.includes(&e.id) && e.keys.contains(k))
                    })
                });
            }
            Leave::CloseTabs(tiles) => {
                let closed: Vec<DraftOf> = tiles
                    .iter()
                    .filter_map(|&t| self.draft_of_tile(t))
                    .collect();
                list.retain(|u| closed.contains(&u.of) && !self.draft_outlives(&u.of, &closed));
            }
            // A script is a file: it stays open.
            _ => list.retain(|u| u.of != DraftOf::Script),
        }
        if !matches!(to, Leave::CloseTabs(_) | Leave::BuildLogic(..))
            && let Some(title) = self.play.edited_profiles()
        {
            list.push(Unsaved {
                of: DraftOf::Profiles,
                title,
            });
        }
        list
    }

    /// Does `to`, after the user decided about the unsaved edits it takes
    /// away.
    pub(super) fn leave(&mut self, to: Leave, ctx: &egui::Context) {
        // What a task gives back belongs to what is open now.
        let stays = match to {
            Leave::CloseTabs(_) => false,
            Leave::Quit => self.quit_after_task(),
            _ => !self.can_leave_task(),
        };
        if stays {
            return;
        }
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
        // Asked about all of them together: the edits of a resource that two
        // of them show are lost with the second one.
        let edited = self.unsaved_before(&Leave::CloseTabs(tiles.clone()));
        let ask: Vec<TileId> = tiles
            .extract_if(.., |t| {
                let of = self.draft_of_tile(*t);
                of.is_some_and(|of| edited.iter().any(|u| u.of == of))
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
        // Clear resolved drafts before switching workspace or leaving the process.
        self.checkpoint_drafts(true);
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
            Leave::BuildLogic(review, out) => self.build_logic_review(review, out),
            Leave::OpenExample(dir, loc) => {
                self.open_document_now(dir.clone(), ctx);
                if self.project_root().as_ref() == Some(&dir) && self.workspace.is_some() {
                    self.open_resource_tab(loc);
                    self.notify(Level::Info, tr("ux.starter_done").to_owned());
                }
            }
            Leave::CloseDocument => self.close_document_now(ctx),
            Leave::NewDocument {
                dir,
                from_workspace,
            } => {
                let made = self.new_document(&dir, from_workspace, ctx);
                if made.is_ok() {
                    // Its page says what to do next.
                    self.open_project_tab();
                }
                if let Err(error) = made {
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
        {
            return;
        }
        if self.quit_after_task() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            return;
        }
        if self.unsaved_before(&Leave::Quit).is_empty() {
            self.checkpoint_drafts(true);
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
                Leave::BuildLogic(..) => tr("project.review_drafts"),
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
