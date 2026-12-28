//! Local outliner collections and camera positions. Bind them to the
//! project's actual loaded stream set, not the next checkbox selection.
mod route;
use super::{LevelView, Node, ObjRef, tr, trf};
use crate::app::document::OpenDocument;
use crate::level_view::camera::FlyCamera;
use doctor_toolkit::project::EditorState;
use doctor_toolkit::workspace::store::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const KEY: &str = "world_outliner_v1";
type Object = (String, [u8; 16]);

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
struct Sets {
    groups: BTreeMap<String, Vec<Object>>,
    cameras: BTreeMap<String, FlyCamera>,
    #[serde(default)]
    route: Option<crate::level_view::camera_route::Route>,
    #[serde(default)]
    runs: [Option<route::Stored>; 2],
}

#[derive(Default)]
pub(super) struct Panel {
    // One panel belongs to one level tab.
    context: Option<(PathBuf, String, u64)>,
    key: String,
    saved: Sets,
    groups: BTreeMap<String, BTreeSet<ObjRef>>,
    name: String,
    error: Option<String>,
    controls: route::Controls,
}

fn read(root: &Path, key: &str) -> Result<(EditorState, Sets), String> {
    let path = root.join(".doctor/editor.json");
    let state: EditorState = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => EditorState::default(),
        Err(e) => return Err(e.to_string()),
    };
    let sets = state
        .other
        .get(KEY)
        .and_then(|v| v.get(key))
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    Ok((state, sets))
}

fn write(root: &Path, key: &str, before: &Sets, after: &Sets) -> Result<(), String> {
    let (mut state, current) = read(root, key)?;
    if current != *before {
        return Err(tr("world_sets.stale").into());
    }
    let saved = state
        .other
        .entry(KEY)
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| tr("world_sets.stale").to_owned())?;
    if *after == Sets::default() {
        saved.remove(key);
    } else {
        saved.insert(
            key.into(),
            serde_json::to_value(after).map_err(|e| e.to_string())?,
        );
    }
    state.write(root).map_err(|e| e.to_string())
}

fn selected(level: &LevelView) -> Vec<Object> {
    let Some((game, _)) = level.game() else {
        return Vec::new();
    };
    level
        .selection()
        .into_iter()
        .filter_map(|r| {
            let (location, _) = level.location_of(r)?;
            Some((
                game.streams().get(location.stream)?.stream_name(),
                level.object(r)?.guid.0,
            ))
        })
        .collect()
}

fn resolve(level: &LevelView, sets: &Sets) -> BTreeMap<String, BTreeSet<ObjRef>> {
    let mut groups = BTreeMap::new();
    if sets.groups.is_empty() {
        return groups;
    }
    let (Some((game, _)), Some(loaded)) = (level.game(), level.level()) else {
        return groups;
    };
    let mut index: HashMap<String, HashMap<[u8; 16], Option<ObjRef>>> = HashMap::new();
    for (group, g) in loaded.groups.iter().enumerate() {
        let Some(stream) = game.streams().get(g.location.stream) else {
            continue;
        };
        let objects = index.entry(stream.stream_name()).or_default();
        for object in &g.objects {
            // An ambiguous GUID must not move edits to the wrong object.
            objects
                .entry(object.guid.0)
                .and_modify(|slot| *slot = None)
                .or_insert(Some(ObjRef {
                    group,
                    object: object.index,
                }));
        }
    }
    for (name, members) in &sets.groups {
        groups.insert(
            name.clone(),
            members
                .iter()
                .filter_map(|(stream, id)| *index.get(stream)?.get(id)?)
                .collect(),
        );
    }
    groups
}

fn scope(id: &str, level: &LevelView) -> Option<String> {
    let (game, _) = level.game()?;
    let mut names = level
        .level()?
        .streams
        .iter()
        .map(|&s| game.streams().get(s).map(|f| f.stream_name()))
        .collect::<Option<Vec<_>>>()?;
    names.sort();
    let snapshot = game.database().map(|db| db.snapshot_sha256());
    Some(sha256_hex(
        &serde_json::to_vec(&(id, game.profile().name, snapshot, names)).ok()?,
    ))
}

enum Change {
    SaveGroup,
    SaveCamera,
    RemoveGroup(String),
    RemoveCamera(String),
    Reload,
}

impl Panel {
    fn load(&mut self, level: &LevelView, doc: &OpenDocument) {
        self.context = Some((doc.root.clone(), doc.id.clone(), level.revision()));
        self.saved = Sets::default();
        self.controls = route::Controls::default();
        self.groups.clear();
        self.name.clear();
        self.error = None;
        self.key = scope(&doc.id, level).unwrap_or_default();
        if self.key.is_empty() {
            self.error = Some(tr("world_sets.stale").into());
            return;
        }
        match read(&doc.root, &self.key) {
            Ok((_, sets)) => {
                self.groups = resolve(level, &sets);
                self.saved = sets;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn change(&mut self, level: &LevelView, doc: &OpenDocument, action: Change) {
        let name = self.name.trim().to_owned();
        let mut next = self.saved.clone();
        match action {
            Change::Reload => {
                self.load(level, doc);
                return;
            }
            Change::SaveGroup => {
                next.groups.insert(name, selected(level));
            }
            Change::SaveCamera => {
                next.cameras.insert(name, level.bookmark());
            }
            Change::RemoveCamera(name) => {
                next.cameras.remove(&name);
            }
            Change::RemoveGroup(name) => {
                next.groups.remove(&name);
            }
        }
        self.store(level, doc, next);
    }

    fn store(&mut self, level: &LevelView, doc: &OpenDocument, next: Sets) {
        match write(&doc.root, &self.key, &self.saved, &next) {
            Ok(()) => {
                self.name.clear();
                self.error = None;
                self.groups = resolve(level, &next);
                self.saved = next;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        level: &mut LevelView,
        doc: Option<&OpenDocument>,
    ) {
        let Some(doc) = doc else {
            self.context = None;
            self.controls = route::Controls::default();
            return;
        };
        ui.collapsing(tr("world_sets.title"), |ui| {
            if !self.context.as_ref().is_some_and(|(path, id, revision)| {
                path == &doc.root && id == &doc.id && *revision == level.revision()
            }) {
                self.load(level, doc);
            }
            if let Some(error) = &self.error {
                ui.colored_label(
                    doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                    error,
                );
            }
            let mut action = None;
            ui.horizontal(|ui| {
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.name)
                        .char_limit(64)
                        .hint_text(tr("world_sets.name"))
                        .desired_width((ui.available_width() - 35.).max(40.)),
                );
                if ui
                    .small_button("↻")
                    .on_hover_text(tr("world_sets.reload"))
                    .clicked()
                {
                    action = Some(Change::Reload);
                }
            });
            let name = self.name.trim();
            let valid = !name.is_empty() && !self.key.is_empty() && !level.busy();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        valid && level.has_selection() && !self.saved.groups.contains_key(name),
                        egui::Button::new(tr("world_sets.group")),
                    )
                    .clicked()
                {
                    action = Some(Change::SaveGroup);
                }
                if ui
                    .add_enabled(
                        valid && !self.saved.cameras.contains_key(name),
                        egui::Button::new(tr("world_sets.camera")),
                    )
                    .clicked()
                {
                    action = Some(Change::SaveCamera);
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("world-collections")
                .max_height(155.)
                .show(ui, |ui| {
                    for (name, objects) in &self.groups {
                        let total = self.saved.groups[name].len();
                        ui.push_id(("group", name), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let label = format!("{name} · {}/{total}", objects.len());
                                ui.add_enabled_ui(!objects.is_empty(), |ui| {
                                    if ui
                                        .selectable_label(level.selection() == *objects, label)
                                        .on_hover_text(tr("world_sets.select"))
                                        .clicked()
                                    {
                                        level.set_selection(
                                            objects.first().copied(),
                                            objects.clone(),
                                        );
                                    }
                                    for hide in [true, false] {
                                        let every = objects.iter().all(|&r| {
                                            if hide {
                                                level.is_hidden(Node::Object(r))
                                            } else {
                                                level.is_locked(Node::Object(r))
                                            }
                                        });
                                        let key = match (hide, every) {
                                            (true, false) => "outliner.hide",
                                            (true, true) => "outliner.show",
                                            (false, false) => "outliner.lock",
                                            (false, true) => "outliner.unlock",
                                        };
                                        if ui
                                            .small_button(tr(key))
                                            .on_hover_text(tr("world_sets.inherited"))
                                            .clicked()
                                        {
                                            for &r in objects {
                                                if hide {
                                                    level.set_hidden(Node::Object(r), !every)
                                                } else {
                                                    level.set_locked(Node::Object(r), !every)
                                                }
                                            }
                                        }
                                    }
                                });
                                if ui
                                    .small_button("×")
                                    .on_hover_text(tr("world_sets.remove"))
                                    .clicked()
                                {
                                    action = Some(Change::RemoveGroup(name.clone()));
                                }
                            })
                        });
                    }
                    for (name, &camera) in &self.saved.cameras {
                        ui.push_id(("camera", name), |ui| {
                            ui.horizontal(|ui| {
                                if ui.button(trf("world_sets.go", &[("name", name)])).clicked()
                                    && !level.goto_bookmark(camera)
                                {
                                    self.error = Some(tr("world_sets.invalid").into());
                                }
                                if ui
                                    .small_button("×")
                                    .on_hover_text(tr("world_sets.remove"))
                                    .clicked()
                                {
                                    action = Some(Change::RemoveCamera(name.clone()));
                                }
                            })
                        });
                    }
                });
            if let Some(action) = action {
                self.change(level, doc, action);
            }
            if !self.key.is_empty()
                && (!self.saved.cameras.is_empty() || self.saved.route.is_some())
            {
                ui.collapsing(tr("camera_route.title"), |ui| {
                    match self.controls.ui(ui, &doc.root, level, &self.saved) {
                        Ok(Some(next)) => self.store(level, doc, next),
                        Ok(None) => {}
                        Err(error) => self.error = Some(error),
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::details::tests::fixture;
    use crate::level_view::Projection;

    #[test]
    fn groups_and_cameras_survive_reopening_only_the_same_project_and_level() {
        let mut f = fixture("outliner-sets");
        let project = tempfile::tempdir().unwrap();
        let mut doc = OpenDocument {
            id: "city".into(),
            root: project.path().to_owned(),
            name: "City".into(),
            own_workspace: true,
        };
        let level = f.app.levels.get_mut(&f.id).unwrap();
        let a = ObjRef {
            group: 0,
            object: 0,
        };
        let b = ObjRef {
            group: 0,
            object: 2,
        };
        level.set_selection(Some(a), [a, b].into());
        let mut panel = Panel::default();
        panel.load(level, &doc);
        panel.name = "Doors".into();
        panel.change(level, &doc, Change::SaveGroup);
        assert!(panel.error.is_none(), "{:?}", panel.error);
        level.set_projection(Projection::Top);
        let camera = level.bookmark();
        panel.name = "Roof".into();
        panel.change(level, &doc, Change::SaveCamera);
        let mut next = Panel::default();
        next.load(level, &doc);
        assert_eq!(next.groups["Doors"], [a, b].into());
        level.set_projection(Projection::Perspective);
        assert!(level.goto_bookmark(next.saved.cameras["Roof"]));
        assert_eq!(level.bookmark(), camera);
        let mut bad = camera;
        bad.eye[0] = f32::NAN;
        assert!(!level.goto_bookmark(bad));
        assert_eq!(level.bookmark(), camera);
        assert!(read(&doc.root, "other-level").unwrap().1.cameras.is_empty());
        next.change(level, &doc, Change::RemoveCamera("Roof".into()));
        panel.change(level, &doc, Change::RemoveGroup("Doors".into()));
        assert!(
            panel.error.is_some(),
            "a stale tab must not overwrite newer changes"
        );
        doc.id = "other".into();
        panel.load(level, &doc);
        assert!(panel.saved.groups.is_empty());
        assert!(panel.saved.cameras.is_empty());
    }
}
