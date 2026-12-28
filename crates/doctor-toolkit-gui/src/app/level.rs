//! Level editor tabs: their edits are recorded in the workspace here, and
//! the shell's level panels (Outliner, Zones, Details) find the level they
//! show.

use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::level::Location;
use doctor_toolkit::level::edit;
use doctor_toolkit::resource::simgroup::{Guid, SimGroup};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf, trn};

use super::BrowserApp;
use super::dock::{DockOp, Pane};
use crate::level_view::{LevelAction, relocate};

/// What one recorded edit says and selects afterwards (several objects
/// after copies of several).
type Recorded = (String, Vec<(Location, usize)>);

impl BrowserApp {
    /// Records an edit of level tab `tab` in the workspace.
    pub(super) fn level_action(&mut self, tab: u64, action: LevelAction) {
        // What is on the screen is not what the edit would be made on.
        if action.is_edit()
            && self
                .levels
                .get(&tab)
                .is_some_and(|l| l.side() == doctor_toolkit::level::Side::Game)
        {
            self.notify(
                super::Level::Warning,
                tr("view.as_game_no_edits").to_owned(),
            );
            return;
        }
        match action {
            LevelAction::StartWizard { task, model } => {
                if let Some(kind) = super::wizard::Kind::from_slug(task) {
                    let start = super::wizard::Start { loc: None, model };
                    self.start_wizard(kind, start);
                }
                return;
            }
            LevelAction::PlayHere { eye, streams } => {
                self.play_here(tab, eye, &streams);
                return;
            }
            action @ (LevelAction::LiveTeleport { .. } | LevelAction::LiveCamera(_)) => {
                self.live_level_action(action);
                return;
            }
            LevelAction::PlaceBuilding {
                recipe,
                position,
                on_ground,
            } => {
                self.place_building(tab, *recipe, position, on_ground);
                return;
            }
            LevelAction::PlaceFile {
                path,
                position,
                on_ground,
                options,
            } => {
                self.place_file_start(tab, path, position, on_ground, options);
                return;
            }
            LevelAction::AskPeople { level, question } => {
                self.ask_people(tab, level, question);
                return;
            }
            LevelAction::ShowZones => {
                self.dock_ops.push(DockOp::ShowPanel(Pane::Zones));
                return;
            }
            LevelAction::ShowInOutliner => {
                if let Some(outline) = self.outliners.get_mut(&tab) {
                    outline.reveal_selection();
                }
                self.dock_ops.push(DockOp::ShowPanel(Pane::Outliner));
                return;
            }
            LevelAction::OpenResource { group } if group.is_added() => {
                self.notify(super::Level::Info, tr("level.group_not_in_file").to_owned());
                return;
            }
            LevelAction::OpenResource { group } => {
                let doc = self.open_resource_tab(crate::nav::Location {
                    stream: group.stream,
                    resource: group.resource,
                });
                self.level_origins.insert(doc, tab);
                return;
            }
            LevelAction::ShowLogic { group, object } => {
                if let Some(game) = &self.game {
                    let stream = game.streams()[group.stream].stream_name();
                    self.open_logic_tab(&format!("stream:{stream}"), Some((group, object)));
                }
                return;
            }
            LevelAction::LiveObject(a) => {
                self.live_object_action(tab, a);
                return;
            }
            LevelAction::Cutscene(a) => {
                self.cine_action(tab, a);
                return;
            }
            _ => {}
        }
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return;
        };
        if let Some(impact) = self.levels.get(&tab).and_then(|l| l.impact(&action)) {
            let reader = match self.workspace_mut() {
                Ok(ws) => ws.reader(),
                Err(error) => {
                    self.notify(super::Level::Error, error);
                    return;
                }
            };
            let scan = impact.clone();
            if let Some(task) = self.run_for(tr("relocate.wait").into(), move || {
                relocate::Scan::read(&game, &index, &reader, &scan)
            }) && let (Some(level), Some(ws)) =
                (self.levels.get_mut(&tab), self.workspace.as_ref())
            {
                level.relocation = Some(relocate::Review::new(level, ws, impact, action, task));
            }
            return;
        }
        self.record_level_action(tab, action, Vec::new());
    }

    pub(super) fn record_level_action(
        &mut self,
        tab: u64,
        action: LevelAction,
        resources: Vec<relocate::Change>,
    ) {
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return;
        };
        let removing = match &action {
            LevelAction::Remove { .. } => true,
            LevelAction::Many { actions, .. } => actions
                .iter()
                .any(|a| matches!(a, LevelAction::Remove { .. })),
            _ => false,
        };
        let taken = self.levels.get(&tab).map(|l| l.guids()).unwrap_or_default();
        let is_taken = |g: &Guid| taken.contains(g);
        let ws = match self.workspace_mut() {
            Ok(ws) => ws,
            Err(error) => {
                self.notify(
                    super::Level::Error,
                    trf("level.cannot_open_workspace", &[("error", &error)]),
                );
                return;
            }
        };
        let result = match action {
            LevelAction::Many { actions, label } => {
                // One operation: undone and redone as one.
                one_operation(ws, &label, |ws| {
                    for change in resources {
                        change.record(&game, ws).map_err(|e| e.to_string())?;
                    }
                    record_many(&game, &index, ws, actions, &is_taken)
                })
                .map(|select| (trf("logic.recorded", &[("what", &label)]), select))
            }
            action => record(&game, &index, ws, action, &is_taken),
        };
        match result {
            Ok((text, select)) => {
                if removing && let Some(level) = self.levels.get_mut(&tab) {
                    level.clear_selection();
                }
                self.status = text;
                self.after_level_edit_selecting(tab, &select);
            }
            Err(error) => {
                // Show what there is (an older version may have been edited).
                for level in self.levels.values_mut() {
                    level.refresh(self.workspace.as_ref(), None);
                }
                self.notify(
                    super::Level::Error,
                    trf("level.cannot_edit", &[("error", &error)]),
                )
            }
        }
    }

    /// After a level edit: write it in direct mode, refresh the marks and the
    /// scenes, selecting `select` in the tab that made the edit.
    pub(super) fn after_level_edit(&mut self, tab: u64, select: Option<(Location, usize)>) {
        let select: Vec<(Location, usize)> = select.into_iter().collect();
        self.after_level_edit_selecting(tab, &select);
    }

    /// [`Self::after_level_edit`] selecting several objects (the copies of
    /// several); the last one is the primary.
    pub(super) fn after_level_edit_selecting(&mut self, tab: u64, select: &[(Location, usize)]) {
        self.level_recorded(tab);
        // The edit may have changed the layout of a staged stream (a
        // cloned model in a new zone): its SimGroups have other places.
        let before = self.restage();
        let select: Vec<(Location, usize)> = match (&before, &self.game) {
            (Some(old), Some(new)) => select
                .iter()
                .filter_map(|&(at, object)| {
                    let at = crate::nav::Location {
                        stream: at.stream,
                        resource: at.resource,
                    };
                    let at = super::staging::remap(old, new, at)?;
                    Some((
                        Location {
                            stream: at.stream,
                            resource: at.resource,
                        },
                        object,
                    ))
                })
                .collect(),
            _ => select.to_vec(),
        };
        self.refresh_status();
        for (&id, level) in &mut self.levels {
            level.refresh(
                self.workspace.as_ref(),
                if id == tab {
                    select.last().copied()
                } else {
                    None
                },
            );
            if id == tab && (select.len() > 1 || before.is_some()) {
                level.select_when_loaded(&select);
            }
        }
        for logic in self.logics.values_mut() {
            logic.refresh();
        }
        self.reload_docs(None);
        if self.direct {
            let status = self.status.clone();
            self.apply_then(false, move |app, _| {
                app.status = format!("{status}; {}", app.status);
            });
        }
    }

    /// Makes the view of level tab `id` when it does not exist yet (also for
    /// a tab of a saved layout).
    pub(super) fn ensure_level(&mut self, id: u64, ctx: &egui::Context) {
        if self.levels.contains_key(&id) {
            return;
        }
        let mut level = crate::level_view::LevelView::new(self.gpu.clone(), ctx);
        if std::mem::replace(&mut self.level_preset_used, true) {
            level.forget_preset();
        }
        // A tab opened for zones ("Open in the level view" of a new zone).
        if let Some(at) = self.zone.open_in_level.iter().position(|(i, _)| *i == id) {
            let (_, zones) = self.zone.open_in_level.swap_remove(at);
            level.load_on_open(zones);
        }
        level.set_saved_sets(self.zone_sets.clone());
        // The first level tab opens with what was loaded last (stage 113),
        // unless it was told what to load; a tab made before the game is
        // open gets it when the game is.
        if self.levels.is_empty() && self.game.is_some() {
            let (zones, camera) = self.last_zones();
            if level.restore_on_open(zones, camera) {
                self.zones_level = Some(id);
            }
        }
        if let (Some(game), Some(index)) = (&self.game, &self.index) {
            level.open_game(game.clone(), index.clone());
        }
        self.levels.insert(id, level);
    }

    /// A level tab: the view alone (stage 53).
    pub(super) fn level_pane(&mut self, ui: &mut egui::Ui, id: u64) {
        self.ensure_level(id, ui.ctx());
        let marks = self.play.live.marks();
        self.last_level = Some(id);
        let level = self.levels.get_mut(&id).expect("just made");
        level.live = marks;
        level.set_classic_camera(self.settings.level.classic_camera);
        level.live_edit = self.play.live.edit_info();
        let action = level.ui(ui, self.workspace.as_ref());
        let approved = level.relocation_ui(ui, self.workspace.as_ref());
        if let Some(error) = level.take_preset_error() {
            self.preset_failed(&error);
        }
        if let Some((action, changes)) = approved {
            self.record_level_action(id, action, changes);
        } else if let Some(action) = action {
            self.level_action(id, action);
        }
    }

    /// A level view with its Zones panel on the left and Details on the
    /// right, inside one tab (the Place wizard: it does not depend on the
    /// panels of the layout).
    pub(super) fn level_with_panels(&mut self, ui: &mut egui::Ui, id: u64) {
        if !self.levels.contains_key(&id) {
            return;
        }
        egui::Panel::left(("embedded-zones", id))
            .resizable(true)
            .default_size(240.0)
            .max_size(420.0)
            .show(ui, |ui| {
                if let Some(level) = self.levels.get_mut(&id) {
                    level.zones_panel(ui, self.workspace.as_ref());
                }
            });
        egui::Panel::right(("embedded-details", id))
            .resizable(true)
            .default_size(360.0)
            .max_size(640.0)
            .show(ui, |ui| self.embedded_details(ui, id));
        egui::CentralPanel::default().show(ui, |ui| self.level_pane(ui, id));
    }

    /// Before the dock is drawn: the level the Outliner, Zones and Details
    /// panels show (the level in front, a wizard's in front, the level drawn
    /// last or any), and which selection Details follows.
    pub(super) fn update_panel_level(&mut self) {
        let alive = |id: &u64| self.levels.contains_key(id);
        let wizard = self
            .front_wizard()
            .and_then(|tab| self.wizards.level_of_tab(tab))
            .filter(alive);
        self.panel_level = self
            .front_level()
            .or(wizard)
            .or(self.last_level.filter(|id| alive(id) && self.live(*id)))
            .or_else(|| {
                self.levels
                    .keys()
                    .copied()
                    .filter(|id| self.live(*id))
                    .min()
            });
        // Details follows the selection made last.
        let mut changed: Vec<u64> = self
            .levels
            .iter()
            .filter(|(id, l)| self.selection_seen.get(id) != Some(&l.selection_serial()))
            .map(|(&id, _)| id)
            .collect();
        changed.sort_unstable();
        for id in changed {
            let serial = self.levels[&id].selection_serial();
            let first = self.selection_seen.insert(id, serial).is_none();
            if !first
                || self.levels[&id].primary().is_some()
                || self.levels[&id].cine_selected().is_some()
            {
                self.inspect = super::details::Focus::Level(id);
            }
        }
        self.selection_seen
            .retain(|id, _| self.levels.contains_key(id));
    }

    /// The wizard tab in front, if any.
    fn front_wizard(&self) -> Option<u64> {
        let tree = self.dock.as_ref()?;
        let wizard = |t| match super::dock::pane(tree, t) {
            Some(Pane::Wizard { id, .. }) => Some(*id),
            _ => None,
        };
        let shown = super::dock::shown_documents(tree);
        self.active_doc
            .filter(|t| shown.contains(t))
            .and_then(wizard)
    }

    /// The Zones panel: the zones the level in front loads and what its
    /// view shows.
    pub(super) fn zones_pane(&mut self, ui: &mut egui::Ui) {
        let Some(level) = self.panel_level.and_then(|id| self.levels.get_mut(&id)) else {
            self.no_level(ui);
            return;
        };
        level.zones_panel(ui, self.workspace.as_ref());
    }

    /// "No level is open" and the command that opens one.
    pub(super) fn no_level(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(tr("level.no_level")).weak());
            let command = super::Command::LevelEditor;
            let mut button = egui::Button::new(command.label());
            if let Some(keys) = command.shortcut_text(ui.ctx()) {
                button = button.shortcut_text(keys);
            }
            if ui.add_enabled(self.enabled(command), button).clicked() {
                self.pending.push(command);
            }
        });
    }
}

/// Records what `edits` does as one operation named `label`: undone and
/// redone as one, written to disk once, and taken back whole when it fails
/// halfway.
pub(super) fn one_operation<T>(
    ws: &mut Workspace,
    label: &str,
    edits: impl FnOnce(&mut Workspace) -> Result<T, String>,
) -> Result<T, String> {
    let since = ws.head();
    ws.begin_batch().map_err(|e| e.to_string())?;
    let done = edits(ws);
    let written = ws.end_batch().map_err(|e| e.to_string());
    let result = done.and_then(|value| {
        written?;
        // One recorded operation too: it gets the name the user sees.
        ws.squash(since, label).map_err(|e| e.to_string())?;
        Ok(value)
    });
    // Nothing recorded: the operations that can be redone stay.
    if result.is_err() && ws.head() > since {
        ws.rollback(since).map_err(|e| {
            trf(
                "level.half_done",
                &[("label", &label), ("error", &e.to_string())],
            )
        })?;
    }
    result
}

/// Records one edit in the workspace.
fn record(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    action: LevelAction,
    is_taken: &dyn Fn(&Guid) -> bool,
) -> Result<Recorded, String> {
    match action {
        LevelAction::SetTransform {
            group,
            object,
            matrix,
        } => edit::set_transform(game, ws, group, object, matrix)
            .map(|changed| {
                let text = if changed {
                    trf("level.moved", &[("object", &object)])
                } else {
                    tr("logic.no_change").to_owned()
                };
                (text, vec![(group, object)])
            })
            .map_err(|e| e.to_string()),
        LevelAction::Duplicate { group, object } => {
            edit::duplicate(game, ws, group, object, [2.0, 0.0, 0.0], is_taken)
                .map(|(copy, guid)| {
                    (
                        trf(
                            "level.duplicated",
                            &[("object", &object), ("copy", &copy), ("guid", &guid)],
                        ),
                        vec![(group, copy)],
                    )
                })
                .map_err(|e| e.to_string())
        }
        LevelAction::Remove { group, object } => edit::remove(game, ws, group, object)
            .map(|dangling| {
                let mut text = trf("level.removed", &[("object", &object)]);
                if dangling > 0 {
                    text += &trn("level.dangling_attributes", dangling as u64, &[]);
                }
                (text, Vec::new())
            })
            .map_err(|e| e.to_string()),
        LevelAction::Add {
            group,
            template,
            model,
            position,
        } => edit::add(
            game,
            index,
            ws,
            group,
            template,
            model,
            Some(position),
            is_taken,
            true,
        )
        .map(|added| {
            let mut text = trf(
                "level.added",
                &[("object", &added.object), ("guid", &added.guid)],
            );
            if let Some(m) = added.model {
                text += &trf("level.added_model", &[("model", &format!("{m:08x}"))]);
            }
            if !added.cloned.is_empty() {
                text += &trf(
                    "level.added_cloned",
                    &[(
                        "resources",
                        &trn("count.resources", added.cloned.len() as u64, &[]),
                    )],
                );
            }
            text += tr("level.added_collision_note");
            (text, vec![(group, added.object)])
        })
        .map_err(|e| e.to_string()),
        LevelAction::AddEmpty { group, class } => {
            use doctor_toolkit::logic_graph::edit::{NodeTemplate, add_node};
            use doctor_toolkit::logic_graph::schema::LogicSchema;
            let schema = LogicSchema::gf2();
            let hash = doctor_toolkit::resource::names::sim_classes()
                .resolve(class.trim())
                .filter(|&h| schema.layout(h).is_some())
                .ok_or_else(|| trf("level.unknown_class", &[("class", &class)]))?;
            add_node(game, index, ws, group, NodeTemplate::Empty(hash), is_taken)
                .map(|(object, guid)| {
                    (
                        trf("level.added", &[("object", &object), ("guid", &guid)]),
                        vec![(group, object)],
                    )
                })
                .map_err(|e| e.to_string())
        }
        LevelAction::Graph {
            graph,
            renumbered,
            label,
        } => doctor_toolkit::level::navgraph::save_graph(
            game,
            ws,
            &graph,
            renumbered.as_deref(),
            &label,
        )
        .map(|saved| {
            let mut text = trf("logic.recorded", &[("what", &label)]);
            if saved.links > 0 {
                text += &trf("navgraph.others_renumbered", &[("count", &saved.links)]);
            }
            (text, Vec::new())
        })
        .map_err(|e| e.to_string()),
        LevelAction::Cover {
            table,
            edits,
            label,
        } => {
            use doctor_toolkit::import::file::FileTarget;
            match table.added_key(game, ws) {
                Some(key) => Ok(FileTarget::Added(key)),
                None => FileTarget::game(game, table.stream, table.resource),
            }
            .and_then(|target| {
                doctor_toolkit::resource::doc::cover::change(game, ws, &target, &edits, &label)
            })
            .map(|changed| {
                let text = if changed {
                    trf("logic.recorded", &[("what", &label)])
                } else {
                    tr("logic.no_change").to_owned()
                };
                (text, Vec::new())
            })
            .map_err(|e| e.to_string())
        }
        LevelAction::Roads { stream, plan } => {
            let stream = game
                .streams()
                .get(stream)
                .ok_or_else(|| tr("navgraph.no_graph").to_owned())?
                .stream_name();
            doctor_toolkit::level::roads::add_roads(game, index, ws, &stream, &plan)
                .map(|added| {
                    let text = trf(
                        "navgraph.roads_added",
                        &[
                            ("graph", &added.key),
                            ("nodes", &added.nodes),
                            ("connections", &added.connections.len()),
                        ],
                    );
                    (text, Vec::new())
                })
                .map_err(|e| e.to_string())
        }
        LevelAction::Save { group, data, label } if group.is_added() => SimGroup::parse(&data)
            .and_then(|g| edit::set_group(game, ws, &group.into(), &g, &label))
            .map(|changed| {
                let text = if changed {
                    trf("logic.recorded", &[("what", &label)])
                } else {
                    tr("logic.no_change").to_owned()
                };
                (text, Vec::new())
            })
            .map_err(|e| e.to_string()),
        LevelAction::Save { group, data, label } => {
            doctor_toolkit::level::compat::check_resource_data(
                game,
                index,
                Some(ws),
                (group.stream, group.resource),
                &data,
            )
            .map_err(|e| e.to_string())
            .and_then(|problems| problems.into_iter().next().map_or(Ok(()), Err))
            .and_then(|()| {
                ws.set_resource(game, group.stream, group.resource, data, &label)
                    .map_err(|e| e.to_string())
            })
            .map(|changed| {
                let text = if changed {
                    trf("logic.recorded", &[("what", &label)])
                } else {
                    tr("logic.no_change").to_owned()
                };
                (text, Vec::new())
            })
        }
        LevelAction::DuplicateTo {
            group,
            object,
            matrix,
        } => {
            // The copy where it was put: one operation.
            let since = ws.head();
            let (copy, guid) = edit::duplicate(game, ws, group, object, [0.0; 3], is_taken)
                .map_err(|e| e.to_string())?;
            let label = trf(
                "level.copied",
                &[("object", &object), ("copy", &copy), ("guid", &guid)],
            );
            let placed = edit::set_transform(game, ws, group, copy, matrix)
                .map_err(|e| e.to_string())
                .and_then(|_| ws.squash(since, &label).map_err(|e| e.to_string()));
            if let Err(e) = placed {
                let _ = ws.rollback(since);
                return Err(e);
            }
            Ok((label, vec![(group, copy)]))
        }
        LevelAction::SaveMany {
            group,
            object,
            data,
            label,
            others,
        } => {
            let label = trn(
                "level.saved_many",
                others.len() as u64 + 1,
                &[("what", &label)],
            );
            let others: Vec<_> = others.into_iter().map(|(at, o)| (at.into(), o)).collect();
            SimGroup::parse(&data)
                .and_then(|after| {
                    doctor_toolkit::level::many::set_attrs_of_many(
                        game,
                        index,
                        ws,
                        &(group.into(), object),
                        &after,
                        &others,
                        &label,
                        true,
                    )
                })
                .map_err(|e| e.to_string())?;
            Ok((trf("logic.recorded", &[("what", &label)]), Vec::new()))
        }
        LevelAction::PlaceTemplate { data, to, at } => {
            let template = SimGroup::parse(&data).map_err(|e| e.to_string())?;
            let copies = edit::place_template(game, index, ws, to, &template, at, is_taken)
                .map_err(|e| e.to_string())?;
            let text = trn("level.pasted", copies.len() as u64, &[]);
            Ok((
                text,
                copies.into_iter().map(|object| (to, object)).collect(),
            ))
        }
        LevelAction::Paste { objects, to, at } => {
            let (found, base) = crate::level_view::clipboard::find(game, ws, &objects)?;
            let offset = base.map_or([0.0; 3], |b| std::array::from_fn(|i| at[i] - b[i]));
            let made = doctor_toolkit::level::many::copy_to(
                game,
                index,
                ws,
                &found,
                &to.into(),
                offset,
                is_taken,
            )
            .map_err(|e| e.to_string())?;
            let text = trn("level.pasted", made.objects.len() as u64, &[]);
            let select = made.objects.iter().map(|(o, _)| (to, *o)).collect();
            Ok((text, select))
        }
        LevelAction::Many { actions, .. } => {
            let select = record_many(game, index, ws, actions, is_taken)?;
            Ok((String::new(), select))
        }
        LevelAction::StartWizard { .. }
        | LevelAction::PlaceBuilding { .. }
        | LevelAction::PlaceFile { .. }
        | LevelAction::ShowLogic { .. }
        | LevelAction::PlayHere { .. }
        | LevelAction::LiveTeleport { .. }
        | LevelAction::LiveCamera(_)
        | LevelAction::LiveObject(_)
        | LevelAction::OpenResource { .. }
        | LevelAction::ShowInOutliner
        | LevelAction::Cutscene(_)
        | LevelAction::AskPeople { .. }
        | LevelAction::ShowZones => Ok((tr("logic.no_change").to_owned(), Vec::new())),
    }
}

/// Records several edits (the caller joins them into one operation):
/// moves of objects of one SimGroup are written together, one write per
/// SimGroup; returns what to select — every copy made, or the last object.
fn record_many(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    actions: Vec<LevelAction>,
    is_taken: &dyn Fn(&Guid) -> bool,
) -> Result<Vec<(Location, usize)>, String> {
    let moves_only = actions
        .iter()
        .all(|a| matches!(a, LevelAction::SetTransform { .. }));
    if moves_only {
        let mut groups: Vec<(Location, Vec<(usize, doctor_toolkit::level::RowMatrix)>)> =
            Vec::new();
        for action in actions {
            if let LevelAction::SetTransform {
                group,
                object,
                matrix,
            } = action
            {
                match groups.iter_mut().find(|(g, _)| *g == group) {
                    Some((_, moves)) => moves.push((object, matrix)),
                    None => groups.push((group, vec![(object, matrix)])),
                }
            }
        }
        let mut select = Vec::new();
        for (group, moves) in groups {
            let mut g = edit::current_group(game, ws, group).map_err(|e| e.to_string())?;
            let mut changed = false;
            for &(object, matrix) in &moves {
                changed |= g.set_transform(object, matrix).map_err(|e| e.to_string())?;
                select.push((group, object));
            }
            if changed {
                let label = trn("level.moved_many", moves.len() as u64, &[]);
                edit::set_group(game, ws, &edit::GroupAt::Game(group), &g, &label)
                    .map_err(|e| e.to_string())?;
            }
        }
        return Ok(select);
    }
    let mut copies = Vec::new();
    let mut originals = Vec::new();
    let mut last = Vec::new();
    for action in actions {
        let original = match &action {
            LevelAction::Duplicate { group, object }
            | LevelAction::DuplicateTo { group, object, .. } => Some((*group, *object)),
            _ => None,
        };
        let (_, select) = record(game, index, ws, action, is_taken)?;
        if let Some(original) = original {
            originals.extend(select.iter().map(|_| original));
            copies.extend(select.iter().copied());
        }
        last = select;
    }
    let at = |list: &[(Location, usize)]| -> Vec<_> {
        list.iter()
            .map(|&(group, object)| (edit::GroupAt::Game(group), object))
            .collect()
    };
    doctor_toolkit::level::many::own_entrances(game, ws, &at(&originals), &at(&copies))
        .map_err(|e| e.to_string())?;
    Ok(if copies.is_empty() { last } else { copies })
}
