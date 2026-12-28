//! Project-owned object templates. Only object data is captured, never
//! models, scripts or an installation path. Resolve references again when
//! placing a copy, including when source and target streams differ.
mod exchange;
mod placement;
use super::{LevelAction, LevelView, ObjRef, tr, trf};
use doctor_toolkit::{
    game::GameInstance, resource::simgroup::SimGroup, workspace::store::sha256_hex,
};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 16 << 20;
const MAX_OBJECTS: usize = 512;
const EXT: &str = ".dtgroup";

fn plain(path: &Path, dir: bool) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other(tr("object_templates.unsafe")));
        }
    }
    if if dir { !meta.is_dir() } else { !meta.is_file() } {
        return Err(io::Error::other(tr("object_templates.unsafe")));
    }
    Ok(())
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 40
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
}

struct Folder {
    dir: PathBuf,
    prefix: String,
}

impl Folder {
    fn new(game: &GameInstance, project: &Path, stream: &str) -> Result<Self, String> {
        let real = |path: &Path| fs::canonicalize(path).map_err(|e| e.to_string());
        let root = real(project)?;
        let dir = root.join("object-templates");
        let game_path = real(game.root())?;
        if root.starts_with(&game_path) || game_path.starts_with(&dir) {
            return Err(tr("object_templates.unsafe").into());
        }
        if let Some(db) = game.database() {
            db.check_output(&dir).map_err(|e| e.to_string())?;
        }
        Ok(Self {
            dir,
            prefix: format!("group-{}-", &sha256_hex(stream.as_bytes())[..16]),
        })
    }

    fn path(&self, name: &str) -> io::Result<PathBuf> {
        if !valid(name) {
            return Err(io::Error::other(tr("object_templates.name_hint")));
        }
        Ok(self.dir.join(format!("{}{name}{EXT}", self.prefix)))
    }

    fn list(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        match plain(&self.dir, true) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(names),
            check => check?,
        }
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let file = item.file_name();
            if let Some(name) = file
                .to_str()
                .and_then(|f| f.strip_prefix(&self.prefix))
                .and_then(|s| s.strip_suffix(EXT))
                && valid(name)
                && plain(&item.path(), false).is_ok()
            {
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }

    // Read filenames once, then match the original stream hash against
    // this game. Never use a filename or template contents as a path.
    fn sources(&self, game: &GameInstance) -> io::Result<Vec<String>> {
        let mut prefixes = std::collections::HashSet::new();
        match plain(&self.dir, true) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            check => check?,
        }
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            if let Some((id, name)) = item
                .file_name()
                .to_str()
                .and_then(|f| f.strip_prefix("group-"))
                .and_then(|f| f.strip_suffix(EXT))
                .and_then(|f| f.split_once('-'))
                && id.len() == 16
                && valid(name)
                && plain(&item.path(), false).is_ok()
            {
                prefixes.insert(id.to_owned());
            }
        }
        let mut names = game
            .streams()
            .iter()
            .map(|s| s.stream_name())
            .filter(|s| prefixes.contains(&sha256_hex(s.as_bytes())[..16]))
            .collect::<Vec<_>>();
        names.sort();
        Ok(names)
    }

    fn save(&self, name: &str, data: &[u8]) -> io::Result<()> {
        let path = self.path(name)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(io::Error::other(tr("object_templates.limit")));
        }
        match fs::create_dir(&self.dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            result => result?,
        }
        plain(&self.dir, true)?;
        self.write(&path, data)
    }

    fn write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(
            path.parent()
                .ok_or_else(|| io::Error::other(tr("object_templates.unsafe")))?,
        )?;
        temp.write_all(self.prefix.as_bytes())?;
        temp.write_all(sha256_hex(data).as_bytes())?;
        temp.write_all(data)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path).map_err(|e| {
            if e.error.kind() == io::ErrorKind::AlreadyExists {
                io::Error::other(tr("object_templates.exists"))
            } else {
                e.error
            }
        })?;
        Ok(())
    }

    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let path = self.path(name)?;
        plain(&self.dir, true)?;
        let (prefix, data) = Self::decode(&path)?;
        if prefix != self.prefix {
            return Err(io::Error::other(tr("object_templates.damaged")));
        }
        Ok(data)
    }

    fn decode(path: &Path) -> io::Result<(String, Vec<u8>)> {
        plain(path, false)?;
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(MAX_BYTES + 128)
            .read_to_end(&mut bytes)?;
        let damaged = || io::Error::other(tr("object_templates.damaged"));
        let (prefix, bytes) = bytes
            .split_at_checked("group-0000000000000000-".len())
            .ok_or_else(damaged)?;
        let prefix = std::str::from_utf8(prefix).map_err(|_| damaged())?;
        let (hash, data) = bytes.split_at_checked(64).ok_or_else(damaged)?;
        if data.len() as u64 > MAX_BYTES || hash != sha256_hex(data).as_bytes() {
            return Err(damaged());
        }
        let g = SimGroup::parse(data).map_err(|_| damaged())?;
        if g.objects.is_empty()
            || g.objects.len() > MAX_OBJECTS
            || g.objects
                .iter()
                .any(|o| o.guid.is_nil() || o.guid.resource_id().is_some())
        {
            return Err(damaged());
        }
        let ids = g
            .objects
            .iter()
            .map(|o| o.guid)
            .collect::<std::collections::HashSet<_>>();
        if ids.len() != g.objects.len()
            || g.objects.iter().any(|o| {
                g.transform(o)
                    .is_some_and(|m| !m.iter().flatten().all(|v| v.is_finite()))
            })
        {
            return Err(damaged());
        }
        Ok((prefix.to_owned(), data.to_vec()))
    }
}

/// Positions in the template are relative to the selected anchor. Objects
/// without a transform retain their logic packets without a synthetic pose.
fn capture(level: &LevelView, anchor: ObjRef) -> Result<Vec<u8>, String> {
    let bad = || tr("object_templates.selection").to_owned();
    let selected = level.selection();
    if selected.len() > MAX_OBJECTS {
        return Err(tr("object_templates.limit").into());
    }
    if !selected.contains(&anchor) {
        return Err(bad());
    }
    let origin = level
        .object(anchor)
        .and_then(|o| o.transform)
        .ok_or_else(bad)?[3];
    let stream = level.location_of(anchor).ok_or_else(bad)?.0.stream;
    let groups = &level.level().ok_or_else(bad)?.groups;
    let mut group = SimGroup::empty();
    for r in selected {
        if !level.can_edit_object(r) || level.location_of(r).ok_or_else(bad)?.0.stream != stream {
            return Err(bad());
        }
        let o = level.object(r).ok_or_else(bad)?;
        let index = group
            .copy_object_from(&groups[r.group].group, r.object, o.guid)
            .map_err(|e| e.to_string())?;
        if let Some(mut matrix) = o.transform {
            for (p, base) in matrix[3][..3].iter_mut().zip(origin) {
                *p -= base;
            }
            if !matrix.iter().flatten().all(|n| n.is_finite()) {
                return Err(bad());
            }
            group
                .set_transform(index, matrix)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(group.encode())
}

#[derive(Default)]
pub(super) struct Library {
    scope: Option<(PathBuf, String)>,
    names: Vec<String>,
    selected: String,
    name: String,
    at: [f32; 3],
    message: String,
    source: String,
    sources: Vec<String>,
    preview: Option<placement::Placement>,
}

impl Library {
    fn refresh(&mut self, folder: Result<Folder, String>) {
        self.names.clear();
        match folder.and_then(|folder| folder.list().map_err(|e| e.to_string())) {
            Ok(names) => self.names = names,
            Err(error) => self.message = error,
        }
        if !self.names.contains(&self.selected) {
            self.selected = self.names.first().cloned().unwrap_or_default();
        }
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        project: Option<&Path>,
        level: &mut LevelView,
        ws: Option<&doctor_toolkit::workspace::Workspace>,
        r: ObjRef,
        out: &mut Vec<LevelAction>,
    ) {
        let Some(project) = project else {
            ui.weak(tr("object_templates.project"));
            return;
        };
        let (Some((game, _)), Some((to, _))) = (level.game(), level.location_of(r)) else {
            return;
        };
        let stream = game.streams()[to.stream].stream_name();
        let scope = (project.to_owned(), stream.clone());
        let game = game.clone();
        let folder = |name: &str| Folder::new(&game, project, name);
        if self.scope.as_ref() != Some(&scope) {
            *self = Self {
                scope: Some(scope),
                source: stream.clone(),
                at: level.in_front(),
                ..Self::default()
            };
            self.sources = folder(&stream)
                .and_then(|f| f.sources(&game).map_err(|e| e.to_string()))
                .unwrap_or_default();
            self.refresh(folder(&stream));
        }
        ui.weak(trf("object_templates.hint", &[("stream", &stream)]));
        ui.horizontal_wrapped(|ui| {
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.name)
                    .char_limit(40)
                    .desired_width(140.)
                    .hint_text(tr("object_templates.name")),
            );
            if ui
                .button(tr("object_templates.save"))
                .on_hover_text(tr("object_templates.name_hint"))
                .clicked()
            {
                let name = self.name.trim().to_owned();
                match capture(level, r).and_then(|bytes| {
                    folder(&stream)?
                        .save(&name, &bytes)
                        .map_err(|e| e.to_string())
                }) {
                    Ok(()) => {
                        self.selected = name;
                        self.name.clear();
                        self.message = tr("object_templates.saved").into();
                        self.source = stream.clone();
                        self.preview = None;
                        self.refresh(folder(&stream));
                    }
                    Err(e) => self.message = e,
                }
            }
        });
        self.exchange_ui(ui, &game, project, level);
        if ui.small_button(tr("object_templates.refresh")).clicked() {
            self.message.clear();
            self.preview = None;
            self.sources = folder(&stream)
                .and_then(|f| f.sources(&game).map_err(|e| e.to_string()))
                .unwrap_or_default();
            self.refresh(folder(&self.source));
        }
        let old = self.source.clone();
        ui.label(tr("template_move.source"));
        egui::ComboBox::from_id_salt("template-origin")
            .selected_text(&self.source)
            .width(ui.available_width().max(48.))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.source, stream.clone(), &stream);
                for s in &self.sources {
                    if *s != stream {
                        ui.selectable_value(&mut self.source, s.clone(), s);
                    }
                }
            });
        if old != self.source {
            self.preview = None;
            self.message.clear();
            self.refresh(folder(&self.source));
        }
        if !self.names.is_empty() {
            let previous = self.selected.clone();
            egui::ComboBox::from_id_salt("object-templates")
                .selected_text(&self.selected)
                .show_ui(ui, |ui| {
                    for name in &self.names {
                        ui.selectable_value(&mut self.selected, name.clone(), name);
                    }
                });
            ui.horizontal_wrapped(|ui| {
                for (axis, name) in self.at.iter_mut().zip(["X", "Y", "Z"]) {
                    ui.label(name);
                    ui.add(egui::DragValue::new(axis).speed(0.1));
                }
                if ui.small_button(tr("object_templates.camera")).clicked() {
                    self.at = level.in_front();
                }
            });
            if previous != self.selected
                || self
                    .preview
                    .as_ref()
                    .is_some_and(|p| !p.current(level, ws, to))
            {
                self.preview = None;
                self.message.clear();
                level.clear_template();
            }
            if self.preview.is_none() && ui.button(tr("template_move.inspect")).clicked() {
                match folder(&self.source)
                    .and_then(|f| f.read(&self.selected).map_err(|e| e.to_string()))
                    .and_then(|data| placement::Placement::new(level, ws, to, &data))
                {
                    Ok(p) => {
                        self.preview = Some(p);
                        self.message.clear();
                    }
                    Err(e) => self.message = e,
                }
            }
            if let Some(p) = &mut self.preview
                && !p.ui(ui, level, ws, self.at, out)
            {
                self.preview = None;
            }
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
    }
}

#[test]
fn two_instances_get_new_ids_keep_offsets_and_connect_only_their_own_objects() {
    use crate::app::Command;
    use crate::app::details::tests::{fixture, frame, r};
    use doctor_toolkit::resource::simgroup::{CLASS_ENTITY, Value};
    let mut f = fixture("template-instances");
    let id = f.id;
    let group = f.group;
    let project = tempfile::tempdir().unwrap();
    let level = f.app.levels.get_mut(&id).unwrap();
    level.set_selection(Some(r(0)), [r(0), r(2)].into());
    let game = level.game().unwrap().0.clone();
    let stream = game.streams()[group.stream].stream_name();
    let mut template = SimGroup::parse(&capture(level, r(0)).unwrap()).unwrap();
    let first = template.objects[0].guid;
    let second = template.objects[1].guid;
    template.add_link(0, second).unwrap();
    template
        .set_class_attr(1, CLASS_ENTITY, 1, Some(Value::Guid(first)))
        .unwrap();
    let folder = Folder::new(&game, project.path(), &stream).unwrap();
    folder.save("Два объекта", &template.encode()).unwrap();
    assert!(folder.save("Два объекта", &template.encode()).is_err());
    assert!(folder.save("../bad", &[]).is_err());
    assert!(
        Folder::new(&game, project.path(), "other")
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
    let second_project = tempfile::tempdir().unwrap();
    let transfer = second_project.path().join("Два объекта.dtgroup");
    folder.export(&game, "Два объекта", &transfer).unwrap();
    assert!(folder.export(&game, "Два объекта", &transfer).is_err());
    assert!(
        folder
            .export(&game, "Два объекта", &game.root().join("test.dtgroup"))
            .is_err()
    );
    let (source, name) = exchange::import(&game, second_project.path(), &transfer, "").unwrap();
    assert_eq!(
        (source.as_str(), name.as_str()),
        (stream.as_str(), "Два объекта")
    );
    assert!(exchange::import(&game, second_project.path(), &transfer, "").is_err());
    let mut broken = fs::read(&transfer).unwrap();
    *broken.last_mut().unwrap() ^= 1;
    fs::write(&transfer, broken).unwrap();
    assert!(exchange::import(&game, second_project.path(), &transfer, "bad").is_err());
    let reopened = Folder::new(&game, second_project.path(), &stream).unwrap();
    assert_eq!(reopened.list().unwrap(), ["Два объекта"]);
    // The disk copy is independent of the selected objects.
    f.app
        .level_action(id, LevelAction::Remove { group, object: 2 });
    let head = f.app.workspace.as_ref().unwrap().head();
    for x in [15., 50.] {
        f.app.level_action(
            id,
            LevelAction::PlaceTemplate {
                data: reopened.read("Два объекта").unwrap(),
                to: group,
                at: [x, 1., 2.],
            },
        );
    }
    assert_eq!(
        f.app.workspace.as_ref().unwrap().head(),
        head + 2,
        "{}",
        f.app.status
    );
    let g = &f.app.levels[&id].level().unwrap().groups[0].group;
    assert_eq!(g.objects.len(), 6);
    let ids: std::collections::HashSet<_> = g.objects.iter().map(|o| o.guid).collect();
    assert_eq!(ids.len(), 6);
    for (i, x) in [(2, 15.), (4, 50.)] {
        let a = &g.objects[i];
        let b = &g.objects[i + 1];
        assert_eq!(a.links, [b.guid]);
        assert_eq!(g.attr(b, CLASS_ENTITY, 1), Some(&Value::Guid(a.guid)));
        assert_eq!(&g.transform(a).unwrap()[3][..3], &[x, 1., 2.]);
        assert_eq!(&g.transform(b).unwrap()[3][..3], &[x + 20., 1., 2.]);
    }
    f.app.pending.push(Command::Undo);
    frame(&f.ctx, &mut f.app);
    assert_eq!(
        f.app.levels[&id].level().unwrap().groups[0].objects.len(),
        4
    );
    fs::write(reopened.path("Два объекта").unwrap(), b"corrupt").unwrap();
    assert!(reopened.read("Два объекта").is_err());
}

#[test]
fn protected_selection_and_redirected_template_folder_are_refused() {
    use crate::app::details::tests::{fixture, r};
    use crate::level_view::Node;
    let mut f = fixture("template-protected");
    let level = f.app.levels.get_mut(&f.id).unwrap();
    level.set_selection(Some(r(0)), [r(0), r(1)].into());
    level.set_hidden(Node::Object(r(1)), true);
    assert!(capture(level, r(0)).is_err());
    let game = level.game().unwrap().0.clone();
    assert!(Folder::new(&game, game.root(), "stream").is_err());
    #[cfg(unix)]
    {
        let project = tempfile::tempdir().unwrap();
        let folder = Folder::new(&game, project.path(), "stream").unwrap();
        std::os::unix::fs::symlink(game.root(), &folder.dir).unwrap();
        assert!(folder.save("group", b"data").is_err());
        assert!(!folder.path("group").unwrap().exists());
    }
}

#[test]
fn copied_entrances_use_their_own_trigger_messages_and_reject_a_partial_set() {
    use crate::app::details::tests::{fixture, r};
    use doctor_toolkit::{
        hash::string_id,
        level::{edit, templates},
        logic_graph::LogicSchema,
        resource::simgroup::{Guid, Value},
    };
    let mut f = fixture("template-entrances");
    let level = f.app.levels.get_mut(&f.id).unwrap();
    level.set_selection(Some(r(0)), [r(0)].into());
    let mut template = SimGroup::parse(&capture(level, r(0)).unwrap()).unwrap();
    let house = template.objects[0].guid;
    let message = |id: Guid, command: &str| Value::String(format!("dt_{id}_{command}"));
    for (class, packet, field, command) in [
        ("Door", "Door", 11, "open"),
        ("TriggerBox", "TriggerBase", 4, "approach"),
        ("MultiManager", "MultiManager", 0, "approach"),
    ] {
        let class = string_id(class);
        let mut id = Guid(*b"DTHOUSECOPYTEST0");
        id.0[15] += template.objects.len() as u8;
        let i = template
            .push_object(class, id, LogicSchema::gf2().layout(class).unwrap())
            .unwrap();
        template
            .set_class_attr(i, string_id(packet), field, Some(message(house, command)))
            .unwrap();
    }
    template
        .set_class_attr(
            3,
            string_id("MultiManager"),
            5,
            Some(message(house, "open")),
        )
        .unwrap();
    let game = f.app.game.clone().unwrap();
    let index = f.app.index.clone().unwrap();
    let ws = f.app.workspace_mut().unwrap();
    let mut broken = template.clone();
    broken.remove_object(2).unwrap();
    let stream = game.streams()[f.group.stream].stream_name();
    let problems = templates::inspect(&game, &index, Some(ws), &stream, &broken)
        .unwrap()
        .problems;
    assert!(problems.contains(&templates::Problem::IncompleteEntrance(house)));
    let mut ids = std::collections::HashSet::from([house]);
    for x in [16., 37.] {
        let copies =
            edit::place_template(&game, &index, ws, f.group, &template, [x, 0., 0.], &|_| {
                false
            })
            .unwrap();
        let g = edit::current_group(&game, ws, f.group).unwrap();
        let id = g.objects[copies[0]].guid;
        assert!(ids.insert(id));
        let attr = |i: usize, class: &str, n| g.attr(&g.objects[copies[i]], string_id(class), n);
        assert_eq!(attr(1, "Door", 11), Some(&message(id, "open")));
        assert_eq!(attr(2, "TriggerBase", 4), Some(&message(id, "approach")));
        assert_eq!(attr(3, "MultiManager", 0), Some(&message(id, "approach")));
        assert_eq!(attr(3, "MultiManager", 5), Some(&message(id, "open")));
    }
}
