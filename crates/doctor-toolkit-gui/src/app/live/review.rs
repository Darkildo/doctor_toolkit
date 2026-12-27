//! Only transforms have an on-disk representation. An undo in the game
//! targets the latest edit of one GUID, regardless of its kind.
use super::{BrowserApp, Cmd, Guid, LiveState, Shared, live, proto, shared, tr, trf};
use proto::{EditKind, EditValue, Matrix, ObjectEdit};
use std::collections::{HashMap, HashSet};

impl Shared {
    pub(super) fn accepts(&self, connection: u64, cmd: &Cmd) -> bool {
        if !self.connected || self.connection != connection {
            return false;
        }
        if cmd.writes()
            && !self
                .hello
                .as_ref()
                .is_some_and(|h| h.edition_ok && h.writes)
        {
            return false;
        }
        match cmd {
            Cmd::ObjectGet(_)
            | Cmd::ObjectMove(..)
            | Cmd::ObjectEnable(..)
            | Cmd::ObjectUndo(_) => self.edits_ok,
            Cmd::State(_)
            | Cmd::SetTime(_)
            | Cmd::SetMoney(_)
            | Cmd::SetVariable(..)
            | Cmd::Stream(..) => self.state_ok,
            Cmd::Camera(_) | Cmd::Textures(_) | Cmd::Control(_) | Cmd::Break(..) => self.debug_ok,
            Cmd::Capture(_) => self.profile_ok && self.hello.as_ref().is_some_and(|h| h.edition_ok),
            Cmd::Show(_) => self.show_ok,
            _ => true,
        }
    }
}

#[derive(Default)]
pub(super) struct Review {
    connection: u64,
    selected: HashSet<u32>,
    // This is a receipt, not a claim about the current undo head.
    kept: HashMap<Guid, (Matrix, usize)>,
    skipped: HashMap<Guid, String>,
}

impl Review {
    fn sync(&mut self, connection: u64) {
        if self.connection != connection {
            *self = Self {
                connection,
                ..Self::default()
            };
        }
    }

    pub(super) fn record(
        &mut self,
        connection: u64,
        done: &live::commit::Committed,
        moves: &[(Guid, Matrix)],
        step: usize,
    ) {
        self.sync(connection);
        self.skipped = done.skipped.iter().cloned().collect();
        let matrices: HashMap<_, _> = moves.iter().copied().collect();
        for (guid, ..) in &done.written {
            if let Some(matrix) = matrices.get(guid) {
                self.kept.insert(*guid, (*matrix, step));
            }
        }
        self.selected.clear();
    }
}

impl LiveState {
    pub(in crate::app) fn leave_edit_workspace(&mut self) {
        self.review = Review::default();
        self.confirm = None;
        self.gizmo_connection = None;
        self.names = Default::default();
    }
}

fn last_moves(edits: &[ObjectEdit]) -> HashMap<Guid, u32> {
    edits
        .iter()
        .filter(|e| e.kind == EditKind::Transform && matches!(e.after, EditValue::Matrix(_)))
        .map(|e| (e.guid, e.id))
        .collect()
}

pub(super) fn moves(edits: &[ObjectEdit], selection: Option<&HashSet<u32>>) -> Vec<(Guid, Matrix)> {
    let last = last_moves(edits);
    edits
        .iter()
        .filter_map(|e| {
            if last.get(&e.guid) != Some(&e.id) || selection.is_some_and(|ids| !ids.contains(&e.id))
            {
                return None;
            }
            let m = e.after.matrix()?;
            m.iter().all(|n| n.is_finite()).then_some((e.guid, *m))
        })
        .collect()
}

impl BrowserApp {
    pub(super) fn live_edits_section(&mut self, ui: &mut egui::Ui, writes: bool) {
        let (connection, edits, ok, version, busy) = {
            let s = shared(&self.play.live.shared);
            if !s.connected {
                return;
            }
            (
                s.connection,
                s.edits.clone(),
                s.edits_ok,
                s.hello.as_ref().map_or(0, |h| h.protocol),
                s.busy,
            )
        };
        if !ok {
            ui.weak(trf("live_review.version", &[("version", &version)]));
            return;
        }
        let mut transfer = None;
        let mut undo = None;
        let mut read = None;
        let ready = self.play.live.names_now().is_some()
            && self.workspace_dir().is_some()
            && self.job.is_none();
        let review = &mut self.play.live.review;
        review.sync(connection);
        egui::CollapsingHeader::new(trf("live.edits", &[("count", &edits.len())]))
            .id_salt("live-edits")
            .show(ui, |ui| {
                ui.weak(tr("live_review.hint"));
                let last = last_moves(&edits);
                let latest: HashMap<_, _> = edits.iter().map(|e| (e.guid, e.id)).collect();
                let available: HashSet<_> = last.values().copied().collect();
                review.selected.retain(|id| available.contains(id));
                egui::ScrollArea::vertical()
                    .id_salt("temporary-edits")
                    .max_height(240.)
                    .show(ui, |ui| {
                        for e in edits.iter().rev() {
                            ui.push_id(e.id, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let title = format!(
                                        "#{} {} {}",
                                        e.id,
                                        proto::guid_hex(&e.guid),
                                        e.note
                                    );
                                    if available.contains(&e.id) {
                                        let mut checked = review.selected.contains(&e.id);
                                        if ui.checkbox(&mut checked, title).changed() {
                                            if checked {
                                                review.selected.insert(e.id);
                                            } else {
                                                review.selected.remove(&e.id);
                                            }
                                        }
                                        if let Some(reason) = review.skipped.get(&e.guid) {
                                            ui.weak(reason);
                                        } else if let Some((m, step)) = review.kept.get(&e.guid)
                                            && e.after == EditValue::Matrix(*m)
                                        {
                                            ui.label(trf("live_review.kept", &[("step", step)]));
                                        } else {
                                            ui.weak(tr("live_review.temporary"));
                                        }
                                    } else {
                                        ui.label(title);
                                        ui.weak(tr(if e.kind == EditKind::Transform {
                                            "live_review.previous"
                                        } else {
                                            "live_review.runtime"
                                        }));
                                    }
                                    if latest.get(&e.guid) == Some(&e.id) {
                                        if ui.small_button(tr("live.edits_read")).clicked() {
                                            read = Some(e.guid);
                                        }
                                        if ui
                                            .add_enabled(
                                                writes && !busy,
                                                egui::Button::new(tr("live_review.undo")).small(),
                                            )
                                            .clicked()
                                        {
                                            undo = Some(Some(e.guid));
                                        }
                                    }
                                });
                            });
                        }
                    });
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !available.is_empty(),
                            egui::Button::new(tr("live_review.select")),
                        )
                        .clicked()
                    {
                        review.selected = available;
                    }
                    let count = review.selected.len();
                    if ui
                        .add_enabled(
                            ready && !busy && count > 0,
                            egui::Button::new(trf("live_review.keep", &[("count", &count)])),
                        )
                        .clicked()
                    {
                        transfer = Some(review.selected.clone());
                    }
                    if ui
                        .add_enabled(
                            writes && !busy && !edits.is_empty(),
                            egui::Button::new(tr("live.edits_undo")),
                        )
                        .clicked()
                    {
                        undo = Some(None);
                    }
                });
                if !ready && !last.is_empty() {
                    ui.weak(tr("live_review.wait"));
                }
            });
        if let Some(g) = read {
            self.play.live.send_for(connection, Cmd::ObjectGet(g));
        }
        if let Some(g) = undo {
            self.play.live.confirm = Some((connection, Cmd::ObjectUndo(g)));
        }
        if let Some(ids) = transfer {
            let tab = self.levels.keys().copied().min().unwrap_or_default();
            self.live_to_workspace(tab, connection, Some(&ids));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn movement(id: u32, key: u8) -> ObjectEdit {
        ObjectEdit {
            id,
            guid: [key; 16],
            kind: EditKind::Transform,
            before: EditValue::Matrix([0.; 16]),
            after: EditValue::Matrix([id as f32; 16]),
            note: String::new(),
        }
    }
    #[test]
    fn only_latest_selected_transforms_can_be_kept() {
        let edits = [
            movement(1, 1),
            movement(2, 2),
            movement(3, 1),
            ObjectEdit {
                kind: EditKind::Shown,
                after: EditValue::Flag(false),
                ..movement(4, 1)
            },
        ];
        assert!(moves(&edits, Some(&HashSet::from([1, 4]))).is_empty());
        assert_eq!(
            moves(&edits, Some(&HashSet::from([3]))),
            [([1; 16], [3.; 16])]
        );
        assert_eq!(moves(&edits, None).len(), 2);
        let mut review = Review::default();
        review.sync(1);
        review.selected.insert(3);
        review.sync(2);
        assert!(review.selected.is_empty());
    }
    #[test]
    fn stale_queue_and_unsupported_or_read_only_module_cannot_write() {
        let cmd = Cmd::ObjectUndo(None);
        let mut state = Shared {
            connected: true,
            connection: 2,
            hello: Some(proto::Hello {
                protocol: 6,
                module: String::new(),
                edition_ok: true,
                edition: String::new(),
                writes: true,
            }),
            ..Default::default()
        };
        assert!(!state.accepts(2, &cmd));
        state.edits_ok = true;
        assert!(state.accepts(2, &cmd));
        assert!(!state.accepts(1, &cmd));
        state.hello.as_mut().unwrap().writes = false;
        assert!(!state.accepts(2, &cmd));
        assert!(state.accepts(2, &Cmd::ObjectGet([0; 16])));
        state.connected = false;
        assert!(!state.accepts(2, &Cmd::ObjectGet([0; 16])));
    }
}
