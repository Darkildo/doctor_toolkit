//! "States…" of a metamodel: the states and levels of detail with what shows
//! them; renaming, new conditions, a new state like another one, removing.
//! Every change is an operation of the workspace
//! ([`doctor_toolkit::state_ops`]).

use doctor_toolkit::resource::metamodel::MetaModel;
use doctor_toolkit::state_ops::{self, StateEdit, StateInfo};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::BrowserApp;
use crate::nav::Location;

#[derive(Default)]
pub(crate) struct StatesWindow {
    target: Option<Location>,
    /// What the window shows, read again after every edit.
    states: Vec<Row>,
    /// Edits of the project when it was read.
    head: usize,
    name: String,
    like: String,
    when: String,
    /// What the last change did, or why it did not.
    message: String,
}

struct Row {
    state: StateInfo,
    name: String,
    when: String,
}

/// `health=1-50, distance=0-40` as a list.
fn list(when: &str) -> Vec<String> {
    (when.split(',').map(str::trim))
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

impl StatesWindow {
    fn read(&mut self, data: &[u8]) -> Result<(), String> {
        let meta = MetaModel::parse(data).map_err(|e| e.to_string())?;
        self.states = (state_ops::list(&meta).into_iter())
            .map(|state| Row {
                name: state.name.clone(),
                when: state.when.join(", "),
                state,
            })
            .collect();
        if !self.states.iter().any(|r| r.state.name == self.like) {
            self.like = (self.states.iter())
                .find(|r| !r.state.transition)
                .map(|r| r.state.name.clone())
                .unwrap_or_default();
        }
        Ok(())
    }

    /// The window; the change asked for in it.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<StateEdit> {
        let mut edit = None;
        ui.label(RichText::new(tr("states.hint")).weak().small());
        let alone = self.states.iter().filter(|r| !r.state.transition).count() < 2;
        egui::Grid::new("states grid")
            .num_columns(4)
            .striped(true)
            .show(ui, |ui| {
                for title in ["states.name", "states.when", "states.parts"] {
                    ui.strong(tr(title));
                }
                ui.end_row();
                for row in &mut self.states {
                    // A cell of a grid is narrow until it holds something wide.
                    let name = ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut row.name)
                            .desired_width(170.0)
                            .min_size(egui::vec2(170.0, 0.0)),
                    );
                    if name.lost_focus() && row.name.trim() != row.state.name {
                        edit = Some(StateEdit::Rename {
                            state: row.state.name.clone(),
                            to: row.name.trim().to_owned(),
                        });
                    }
                    if row.state.transition {
                        ui.label(tr("states.transition"));
                    } else {
                        let when = ui.add(
                            doctor_toolkit_mods::theme::line_edit(&mut row.when)
                                .hint_text(tr("states.always"))
                                .desired_width(240.0)
                                .min_size(egui::vec2(240.0, 0.0)),
                        );
                        if when.lost_focus() && row.when != row.state.when.join(", ") {
                            edit = Some(StateEdit::When {
                                state: row.state.name.clone(),
                                when: list(&row.when),
                            });
                        }
                    }
                    ui.label(row.state.parts.len().to_string())
                        .on_hover_text(row.state.parts.join("\n"));
                    let can = row.state.transition || !alone;
                    if (ui.add_enabled(can, egui::Button::new(tr("states.remove"))))
                        .on_hover_text(tr("states.remove_hint"))
                        .clicked()
                    {
                        edit = Some(StateEdit::Remove {
                            state: row.state.name.clone(),
                        });
                    }
                    ui.end_row();
                }
            });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("states.new"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.name)
                    .hint_text("State_damaged")
                    .desired_width(150.0),
            );
            ui.label(tr("states.like"));
            egui::ComboBox::from_id_salt("states like")
                .selected_text(self.like.clone())
                .show_ui(ui, |ui| {
                    for row in self.states.iter().filter(|r| !r.state.transition) {
                        let name = row.state.name.clone();
                        ui.selectable_value(&mut self.like, name.clone(), name);
                    }
                });
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.when)
                    .hint_text("health=1-50")
                    .desired_width(170.0),
            );
            let ready = !self.name.trim().is_empty() && !self.when.trim().is_empty();
            if (ui.add_enabled(ready, egui::Button::new(tr("states.add")))).clicked() {
                edit = Some(StateEdit::Add {
                    name: self.name.trim().to_owned(),
                    like: self.like.clone(),
                    when: list(&self.when),
                });
            }
        });
        ui.label(RichText::new(tr("states.model_hint")).weak().small());
        if !self.message.is_empty() {
            ui.separator();
            ui.label(&self.message);
        }
        edit
    }
}

impl BrowserApp {
    /// The button next to "Import model…" of a metamodel.
    pub(super) fn states_button(&mut self, ui: &mut egui::Ui, loc: Location) {
        if (ui.button(tr("states.open")))
            .on_hover_text(tr("states.open_hint"))
            .clicked()
        {
            self.open_states(loc);
        }
    }

    pub(super) fn open_states(&mut self, loc: Location) {
        self.states_window = StatesWindow {
            target: Some(loc),
            ..Default::default()
        };
        self.read_states();
    }

    fn read_states(&mut self) {
        let Some(loc) = self.states_window.target else {
            return;
        };
        let read = (self.current_data(loc)).and_then(|data| self.states_window.read(&data));
        if let Err(e) = read {
            self.states_window.message = e;
        }
        self.states_window.head = self.workspace.as_ref().map_or(0, |ws| ws.head());
    }

    pub(super) fn show_states(&mut self, ctx: &egui::Context) {
        let Some(loc) = self.states_window.target else {
            return;
        };
        // Undo and imports change it too.
        if self.workspace.as_ref().map_or(0, |ws| ws.head()) != self.states_window.head {
            self.read_states();
        }
        let mut open = true;
        let mut edit = None;
        crate::app::theme::window(ctx, tr("states.title"))
            .open(&mut open)
            .default_width(640.0)
            .show(ctx, |ui| edit = self.states_window.ui(ui));
        if !open {
            self.states_window.target = None;
        }
        if let Some(edit) = edit {
            self.edit_states(loc, edit);
        }
    }

    /// Makes one change of the states and records it.
    pub(super) fn edit_states(&mut self, loc: Location, edit: StateEdit) {
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return;
        };
        let done = self.workspace_mut().and_then(|ws| {
            state_ops::edit(&game, ws, &index, loc.stream, loc.resource, &[edit], false)
                .map_err(|e| e.to_string())
        });
        self.states_window.message = match &done {
            Ok(r) if r.changed.is_empty() => tr("import.no_change").to_owned(),
            Ok(r) => [
                vec![trf("states.done", &[("n", &r.changed.len())])],
                r.notes.clone(),
                r.warnings.clone(),
            ]
            .concat()
            .join("\n"),
            Err(e) => e.clone(),
        };
        if done.is_ok() {
            self.states_window.name.clear();
            self.after_edit(Some(loc.stream));
        }
        self.read_states();
    }
}

#[cfg(test)]
mod tests {
    use doctor_toolkit::state_ops::StateEdit;
    use doctor_toolkit::testing as mini;

    #[test]
    fn a_state_is_added_and_undone_in_the_window() {
        let mut f = crate::app::shell_tests::fixture("states-window");
        let dir = f.game_dir();
        mini::write_town(&dir).unwrap();
        f.open(&dir);
        let stream = f.at(mini::YARD, 0).stream;
        let game = f.app.game.clone().unwrap();
        let file = game.open_stream(stream).unwrap();
        let metamodel = doctor_toolkit::resource::logic::TYPE_METAMODEL;
        let resource = (file.layout().resources.iter())
            .position(|r| r.header.type_id == metamodel)
            .unwrap();
        let loc = f.at(mini::YARD, resource);
        f.app.open_states(loc);
        let first = f.app.states_window.states[0].state.name.clone();
        assert_eq!(f.app.states_window.like, first);
        let count = f.app.states_window.states.len();
        let add = StateEdit::Add {
            name: "State_damaged".into(),
            like: first,
            when: super::list("health=1-50"),
        };
        f.app.edit_states(loc, add);
        let shown: Vec<_> = (f.app.states_window.states.iter())
            .map(|r| r.state.name.clone())
            .collect();
        assert!(shown.contains(&"State_damaged".to_owned()), "{shown:?}");
        assert!(!f.app.states_window.message.is_empty());
        f.app.workspace_mut().unwrap().undo().unwrap();
        // The next frame reads it again.
        let ctx = f.ctx.clone();
        let mut output = ctx.run_ui(Default::default(), |ui| f.app.show_states(ui.ctx()));
        output.textures_delta.clear();
        assert_eq!(f.app.states_window.states.len(), count);
    }
}
