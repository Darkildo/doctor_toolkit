//! Logic graph tabs: opening them and recording their edits.

use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::level::Location;
use doctor_toolkit::logic_graph::edit::{self, NodeTemplate};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf, trn};

use super::BrowserApp;
use super::dock::{DockOp, Pane};
use super::level::one_operation;
use crate::logic_editor::{self, LogicAction, LogicEditor, NewNode, ObjectRef};

impl BrowserApp {
    /// `DOCTOR_TOOLKIT_GUI_LOGIC=<scope>[;find=<text>][;show][;run=<inputs>][;until=<s>]`
    /// opens a logic tab (for screenshots and checks); `show`
    /// then shows the first found node in the level view; `run` switches the
    /// run mode on with these start inputs (`|` between them) and runs to
    /// `until` seconds (or until nothing is left).
    pub(super) fn logic_preset(&mut self) {
        let Ok(spec) = std::env::var("DOCTOR_TOOLKIT_GUI_LOGIC") else {
            return;
        };
        let mut parts = spec.split(';');
        let scope = parts.next().unwrap_or_default().to_owned();
        let until = spec
            .split(';')
            .find_map(|p| p.strip_prefix("until="))
            .and_then(|t| t.parse::<f64>().ok());
        self.open_logic_tab(&scope, None);
        let id = self.logics.keys().copied().next();
        for part in parts {
            let Some(editor) = id.and_then(|id| self.logics.get_mut(&id)) else {
                continue;
            };
            if let Some(find) = part.strip_prefix("find=") {
                editor.find_after_load(find);
            } else if part == "show" {
                editor.preset_show = true;
            } else if let Some(inputs) = part.strip_prefix("run=") {
                editor.preset_run(&inputs.replace('|', ";"), until);
            } else if part == "live" {
                // Stage 35: the Live layer on (with DOCTOR_TOOLKIT_GUI_LIVE).
                editor.live.on = true;
            }
        }
        // In the Asset Editor layout (stage 56), with Details beside it;
        // without layouts per screen, alone over the window as before.
        if let Some(id) = id
            && !self.layouts.remember
        {
            self.dock_ops.push(DockOp::Maximize(Some(id)));
        }
    }

    /// Opens the logic graph of `scope` in the last logic tab (a new one when
    /// there is none), selecting `select`. An empty scope keeps the tab's.
    pub(super) fn open_logic_tab(&mut self, scope: &str, select: Option<(Location, usize)>) {
        self.logic_tab(scope, select);
    }

    pub(super) fn open_mission_live(&mut self, report: &doctor_toolkit::mission::Report) {
        if let Some(scope) = &report.scope {
            let editor = self.logic_tab(scope, None);
            editor
                .live
                .watch_mission(&report.id, report.goals.iter().map(|g| g.text.clone()));
        }
    }

    fn logic_tab(&mut self, scope: &str, select: Option<(Location, usize)>) -> &mut LogicEditor {
        let existing = self.logics.keys().copied().find(|&id| self.live(id));
        let id = match existing {
            Some(id) => {
                self.dock_ops.push(DockOp::Focus(id));
                id
            }
            None => {
                let id = self.new_pane_id();
                self.dock_ops.push(DockOp::Open(Pane::Logic {
                    id,
                    scope: scope.to_owned(),
                }));
                id
            }
        };
        let dir = self.workspace_dir();
        let editor = self.logics.entry(id).or_insert_with(|| {
            let mut editor = LogicEditor::new(scope);
            if let (Some(game), Some(index), Some(dir)) = (&self.game, &self.index, dir) {
                editor.open_game(game.clone(), index.clone(), dir);
            }
            editor
        });
        if !scope.is_empty() {
            editor.set_scope(scope, select);
        }
        editor
    }

    /// A logic tab: made when first shown (also for a tab of a saved layout).
    pub(super) fn logic_pane(&mut self, ui: &mut egui::Ui, id: u64, scope: &mut String) {
        if !self.logics.contains_key(&id) {
            let mut editor = LogicEditor::new(scope);
            if let (Some(game), Some(index), Some(dir)) =
                (&self.game, &self.index, self.workspace_dir())
            {
                editor.open_game(game.clone(), index.clone(), dir);
            }
            self.logics.insert(id, editor);
        }
        let details = self.details_follow();
        let root = self.project_root();
        let editor = self.logics.get_mut(&id).expect("just made");
        editor.scenario_source(root, self.store.dir.clone());
        let action = editor.ui(ui, self.workspace.as_ref(), details);
        // The layout keeps the scope for the next start.
        if editor.scope() != scope.as_str() {
            *scope = editor.scope().to_owned();
        }
        if let Some(action) = action {
            let ctx = ui.ctx().clone();
            self.logic_action(action, &ctx);
        }
    }

    /// Records an edit of a logic tab in the workspace.
    pub(super) fn logic_action(&mut self, action: LogicAction, ctx: &egui::Context) {
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return;
        };
        match action {
            LogicAction::ShowInLevel { group, object } => {
                self.open_level_for(group, object, ctx);
                return;
            }
            LogicAction::OpenGroup(group) => {
                self.open_resource_tab(crate::nav::Location {
                    stream: group.stream,
                    resource: group.resource,
                });
                return;
            }
            _ => {}
        }
        let taken = self
            .levels
            .values()
            .flat_map(|l| l.guids())
            .collect::<std::collections::HashSet<_>>();
        let ws = match self.workspace_mut() {
            Ok(ws) => ws,
            Err(error) => {
                self.status = trf("level.cannot_open_workspace", &[("error", &error)]);
                return;
            }
        };
        let result = record(&game, &index, ws, action, &|g| taken.contains(g));
        match result {
            Ok(text) => {
                self.status = text;
                self.after_edit(None);
            }
            Err(error) => {
                // The graph may show an older version: read it again.
                for logic in self.logics.values_mut() {
                    logic.edit_refused();
                }
                self.notify(
                    super::Level::Error,
                    trf("logic.cannot_edit", &[("error", &error)]),
                );
            }
        }
    }

    /// Opens the level tab on the zone of an object and selects it.
    pub(super) fn open_level_for(&mut self, group: Location, object: usize, ctx: &egui::Context) {
        let existing = self.levels.keys().copied().find(|&id| self.live(id));
        let id = match existing {
            Some(id) => {
                self.dock_ops.push(DockOp::Focus(id));
                id
            }
            None => {
                let id = self.new_pane_id();
                self.dock_ops.push(DockOp::Open(Pane::Level { id }));
                let mut level = crate::level_view::LevelView::new(self.gpu.clone(), ctx);
                level.forget_preset();
                if let (Some(game), Some(index)) = (&self.game, &self.index) {
                    level.open_game(game.clone(), index.clone());
                }
                self.levels.insert(id, level);
                id
            }
        };
        if let Some(level) = self.levels.get_mut(&id) {
            level.show_object(group, object);
        }
    }
}

/// Records one edit of a graph; several objects are one operation, and an
/// edit that fails halfway leaves nothing behind.
fn record(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    action: LogicAction,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<String, String> {
    match action {
        LogicAction::Apply {
            objects,
            changes,
            label,
        } => {
            check_objects(game, ws, &objects)?;
            let changed =
                edit::apply(game, index, ws, &changes, &label).map_err(|e| e.to_string())?;
            Ok(if changed {
                trf("logic.recorded", &[("what", &label)])
            } else {
                tr("logic.no_change").to_owned()
            })
        }
        LogicAction::AddNodes(adds) => {
            let label = trn("logic.added_nodes", adds.len() as u64, &[]);
            one_operation(ws, &label, |ws| {
                for (group, new) in &adds {
                    add_node(game, index, ws, *group, new, taken)?;
                }
                Ok(())
            })?;
            Ok(label)
        }
        LogicAction::RemoveNodes(mut nodes) => {
            check_objects(game, ws, &nodes)?;
            // Later objects first: removing one shifts the indices after it.
            nodes.sort_by_key(|n| {
                (
                    n.group.stream,
                    n.group.resource,
                    std::cmp::Reverse(n.object),
                )
            });
            nodes.dedup();
            let count = trn("count.nodes", nodes.len() as u64, &[]);
            let label = trf("logic.op_remove", &[("nodes", &count)]);
            let dangling = one_operation(ws, &label, |ws| {
                let mut dangling = 0;
                for n in &nodes {
                    dangling += edit::remove_node(game, ws, n.group, n.object)
                        .map_err(|e| e.to_string())?;
                }
                Ok(dangling)
            })?;
            Ok(trf(
                "logic.removed",
                &[
                    ("nodes", &count),
                    ("dangling", &trn("count.attributes", dangling as u64, &[])),
                ],
            ))
        }
        LogicAction::ShowInLevel { .. } | LogicAction::OpenGroup(_) => Ok(String::new()),
    }
}

/// Refuses an edit when an object it names is not the one the graph showed
/// (something else changed the SimGroup since): the number would name its
/// neighbour.
fn check_objects(game: &GameInstance, ws: &Workspace, objects: &[ObjectRef]) -> Result<(), String> {
    let mut groups = std::collections::HashMap::new();
    for o in objects {
        let group = match groups.entry(o.group) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(
                logic_editor::read_group(game, Some(ws), o.group).map_err(|e| e.to_string())?,
            ),
        };
        if !logic_editor::is_object(group, o) {
            return Err(logic_editor::changed_since(game, o));
        }
    }
    Ok(())
}

fn add_node(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    group: Location,
    new: &NewNode,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<(), String> {
    let template = match new {
        NewNode::Copied(source, object) => {
            return edit::add_copy(game, index, ws, group, source, *object, taken)
                .map(|_| ())
                .map_err(|e| e.to_string());
        }
        NewNode::Like(o) => {
            check_objects(game, ws, std::slice::from_ref(o))?;
            NodeTemplate::Copy(o.group, o.object)
        }
        NewNode::LikeClass(at, object, class) => {
            // The index of messages may be older than the workspace: any
            // object of the class will do, another one will not.
            let same = logic_editor::read_group(game, Some(ws), *at)
                .ok()
                .and_then(|g| g.objects.get(*object).map(|o| o.class))
                == Some(*class);
            if same {
                NodeTemplate::Copy(*at, *object)
            } else {
                NodeTemplate::Empty(*class)
            }
        }
        NewNode::Empty(class) => NodeTemplate::Empty(*class),
    };
    edit::add_node(game, index, ws, group, template, taken)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
