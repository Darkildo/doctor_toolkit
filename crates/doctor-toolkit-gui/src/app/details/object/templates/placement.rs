use super::{LevelAction, LevelView, tr, trf};
use doctor_toolkit::{
    level::{
        Location,
        templates::{self, Check, Problem},
    },
    resource::simgroup::SimGroup,
    workspace::Workspace,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Inspection = Result<(SimGroup, Check), String>;

pub(super) struct Placement {
    original: SimGroup,
    models: BTreeSet<u32>,
    choices: BTreeMap<u32, u32>,
    filter: String,
    selection: u64,
    revision: u64,
    head: Option<usize>,
    to: Location,
    pending: Option<Receiver<Inspection>>,
    result: Option<Inspection>,
}

impl Placement {
    pub(super) fn new(
        level: &LevelView,
        ws: Option<&Workspace>,
        to: Location,
        data: &[u8],
    ) -> Result<Self, String> {
        let original = SimGroup::parse(data).map_err(|e| e.to_string())?;
        let models = original
            .objects
            .iter()
            .filter_map(|o| original.model(o))
            .collect();
        let mut this = Self {
            original,
            models,
            choices: BTreeMap::new(),
            filter: String::new(),
            selection: level.selection_serial(),
            revision: level.revision(),
            head: ws.map(Workspace::head),
            to,
            pending: None,
            result: None,
        };
        this.check(level, ws);
        Ok(this)
    }

    fn check(&mut self, level: &LevelView, ws: Option<&Workspace>) {
        let Some((game, index)) = level.game() else {
            return;
        };
        let game = game.clone();
        let index = index.clone();
        let stream = game.streams()[self.to.stream].stream_name();
        let original = self.original.clone();
        let choices = self.choices.clone();
        let ws = ws.cloned();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.result = None;
        std::thread::spawn(move || {
            let result = (|| {
                let template = templates::replace_models(&original, &choices)?;
                let checked = templates::inspect(&game, &index, ws.as_ref(), &stream, &template)?;
                Ok((template, checked))
            })()
            .map_err(|e: doctor_toolkit::Error| e.to_string());
            let _ = tx.send(result);
        });
    }

    pub(super) fn current(&self, level: &LevelView, ws: Option<&Workspace>, to: Location) -> bool {
        self.to == to
            && self.revision == level.revision()
            && self.selection == level.selection_serial()
            && self.head == ws.map(Workspace::head)
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        level: &mut LevelView,
        ws: Option<&Workspace>,
        at: [f32; 3],
        out: &mut Vec<LevelAction>,
    ) -> bool {
        if ui.button(tr("dialog.cancel")).clicked() {
            level.clear_template();
            return false;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(done) => self.result = Some(done),
                Err(TryRecvError::Disconnected) => {
                    self.result = Some(Err(tr("template_move.retry").into()))
                }
                Err(TryRecvError::Empty) => {
                    ui.spinner();
                    level.preview_template(&self.original, at);
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(50));
                    return true;
                }
            }
            self.pending = None;
        }
        let Some(result) = &self.result else {
            return false;
        };
        let (template, checked) = match result {
            Err(e) => {
                ui.colored_label(ui.visuals().warn_fg_color, e);
                return true;
            }
            Ok(pair) => pair,
        };
        level.preview_template(template, at);
        ui.weak(tr("template_move.preview_hint"));
        ui.label(trf(
            "template_move.count",
            &[
                ("objects", &template.objects.len()),
                ("internal", &checked.internal),
                ("external", &checked.external),
            ],
        ));
        if !self.models.is_empty() {
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                    .hint_text(tr("template_move.filter")),
            );
        }
        let query = self.filter.to_ascii_lowercase();
        let mut changed = false;
        for old in &self.models {
            let current = self.choices.entry(*old).or_insert(*old);
            ui.label(format!("{} {old:08x}", tr("template_move.model")));
            egui::ComboBox::from_id_salt(("template-model", old))
                .width(ui.available_width().max(48.))
                .selected_text(format!("{current:08x}"))
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(
                            current,
                            *old,
                            format!("{} {old:08x}", tr("template_move.original")),
                        )
                        .changed();
                    let choices: Vec<_> = checked
                        .models
                        .iter()
                        .filter_map(|(id, stream)| {
                            let text = format!("{id:08x} · {stream}");
                            (query.is_empty() || text.contains(&query)).then_some((*id, text))
                        })
                        .collect();
                    egui::ScrollArea::vertical()
                        .id_salt(("model-list", old))
                        .max_height(175.)
                        .show_rows(ui, 20., choices.len(), |ui, range| {
                            for i in range {
                                let (id, label) = &choices[i];
                                if ui
                                    .add(
                                        egui::Button::selectable(*current == *id, label).truncate(),
                                    )
                                    .on_hover_text(label)
                                    .clicked()
                                    && *current != *id
                                {
                                    *current = *id;
                                    changed = true;
                                }
                            }
                        });
                });
        }
        if changed {
            self.check(level, ws);
            ui.ctx().request_repaint();
            return true;
        }
        if !checked.problems.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("template-problems")
                .max_height(170.)
                .show(ui, |ui| {
                    for issue in &checked.problems {
                        ui.colored_label(ui.visuals().warn_fg_color, problem(issue));
                    }
                });
        }
        let valid = checked.problems.is_empty()
            && at.iter().all(|n| n.is_finite())
            && level.side() == doctor_toolkit::level::Side::Edited;
        if ui
            .add_enabled(valid, egui::Button::new(tr("object_templates.place")))
            .clicked()
        {
            out.push(LevelAction::PlaceTemplate {
                data: template.encode(),
                to: self.to,
                at,
            });
            level.clear_template();
            return false;
        }
        true
    }
}

fn problem(issue: &Problem) -> String {
    match issue {
        Problem::IncompleteEntrance(id) => format!("{} {id}", tr("object_templates.entrance")),
        Problem::MissingModel(id) => format!("{} {id:08x}", tr("template_move.missing_model")),
        Problem::MissingResource(kind, id) => format!(
            "{} {kind:08x} / {id:08x}",
            tr("template_move.missing_resource")
        ),
        Problem::IncompletePair(key) => format!("{} {key}", tr("template_move.pair")),
        Problem::Object(id, count) => {
            trf("template_move.external", &[("id", id), ("count", count)])
        }
        Problem::Incompatible(message) => message.clone(),
    }
}

#[test]
fn previewing_a_template_from_another_stream_makes_no_edits() {
    use super::{Folder, capture};
    use crate::app::details::tests::{fixture_with, r};
    use doctor_toolkit::testing as mini;
    let mut f = fixture_with("template-cross", |root| mini::write_town(root).unwrap());
    let level = f.app.levels.get_mut(&f.id).unwrap();
    let project = tempfile::tempdir().unwrap();
    level.set_selection(Some(r(0)), [r(0), r(2)].into());
    let game = level.game().unwrap().0.clone();
    let stream = game.streams()[f.group.stream].stream_name();
    let source = Folder::new(&game, project.path(), &stream).unwrap();
    source.save("Pair", &capture(level, r(0)).unwrap()).unwrap();
    let dest = Folder::new(&game, project.path(), mini::YARD).unwrap();
    assert!(dest.list().unwrap().is_empty());
    assert_eq!(dest.sources(&game).unwrap(), [stream]);
    let to = Location {
        stream: game.find_stream(mini::YARD).unwrap(),
        resource: mini::YARD_SIMGROUP,
    };
    let ws = f.app.workspace.as_ref().unwrap();
    let before = ws.head();
    let pending = Placement::new(level, Some(ws), to, &source.read("Pair").unwrap()).unwrap();
    assert!(pending.current(level, Some(ws), to));
    assert!(!pending.current(level, Some(ws), f.group));
    let (template, report) = pending
        .pending
        .unwrap()
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert!(report.models.contains_key(&mini::CRATE_MODEL_ID));
    assert_eq!(template.objects.len(), 2);
    level.preview_template(&template, [7., 8., 9.]);
    level.clear_template();
    assert_eq!(ws.head(), before);
}

#[test]
fn imported_group_reports_missing_model_and_guid_without_editing_the_level() {
    use super::{Folder, capture, exchange};
    use crate::app::details::tests::{fixture, r};
    use doctor_toolkit::{level::edit, resource::simgroup::Guid};
    let mut f = fixture("template-missing");
    let game = f.app.game.clone().unwrap();
    let index = f.app.index.clone().unwrap();
    let level = f.app.levels.get_mut(&f.id).unwrap();
    level.set_selection(Some(r(0)), [r(0)].into());
    let stream = game.streams()[f.group.stream].stream_name();
    let mut group = SimGroup::parse(&capture(level, r(0)).unwrap()).unwrap();
    let external = Guid(*b"MISSINGFORTEST01");
    group.set_model(0, Some(0xbad0)).unwrap();
    group.add_link(0, external).unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let path = b.path().join("Group.dtgroup");
    let source = Folder::new(&game, a.path(), &stream).unwrap();
    source.save("Group", &group.encode()).unwrap();
    source.export(&game, "Group", &path).unwrap();
    let (src, name) = exchange::import(&game, b.path(), &path, "Broken").unwrap();
    let data = Folder::new(&game, b.path(), &src)
        .unwrap()
        .read(&name)
        .unwrap();
    let ws = f.app.workspace.as_mut().unwrap();
    let before = ws.head();
    let pending = Placement::new(level, Some(ws), f.group, &data).unwrap();
    let (group, report) = pending
        .pending
        .unwrap()
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(report.problems.contains(&Problem::MissingModel(0xbad0)));
    assert!(report.problems.contains(&Problem::Object(external, 0)));
    assert!(edit::place_template(&game, &index, ws, f.group, &group, [0.; 3], &|_| false).is_err());
    assert_eq!(ws.head(), before);
}
