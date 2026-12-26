//! Replacement scope is explicit, and the immutable preview is discarded on
//! any input change. The project workspace is reopened and locked on commit.
use std::collections::BTreeSet;

use doctor_toolkit::Error;
use doctor_toolkit::asset_catalog::{Group, Replacement};
use doctor_toolkit::hash::sdbm;
use doctor_toolkit::workspace::WorkspaceLock;

use super::*;

pub(super) struct Editor {
    pub(super) revision: u64,
    undo: Option<String>,
    redo: Option<String>,
    input: Option<Input>,
    scope: Scope,
    checked: BTreeSet<usize>,
    preview: Option<Arc<Replacement>>,
    pub(super) stale: bool,
}

#[derive(Clone)]
enum Input {
    Asset(ResourceKey),
    File(PathBuf),
}

impl Input {
    fn label(&self) -> String {
        match self {
            Self::Asset(k) => k.to_string(),
            Self::File(p) => p.display().to_string(),
        }
    }

    fn accepts(&self, key: &ResourceKey) -> bool {
        let kind = key.type_id;
        match self {
            Self::Asset(other) => {
                key != other
                    && kind == other.type_id
                    && (kind == sdbm(b"mesh") || kind == sdbm(b"tg4h") || key.ids == other.ids)
            }
            Self::File(_) => kind == sdbm(b"tg4h"),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    One,
    Selection,
    All,
}

pub(super) enum Edit {
    Replace(Arc<Replacement>),
    Undo,
    Redo,
}

fn stale() -> Error {
    Error::InvalidArgument(tr("unique.stale").to_owned())
}

impl Edit {
    fn perform(self, game: &GameInstance, workspace: &mut Workspace, revision: u64) -> Result<()> {
        if revision != workspace.manifest().revision {
            return Err(stale());
        }
        match self {
            Edit::Replace(plan) => {
                plan.apply(game, workspace)?;
            }
            Edit::Undo => {
                workspace.undo()?;
            }
            Edit::Redo => {
                workspace.redo()?;
            }
        }
        Ok(())
    }
}

impl Editor {
    pub(super) fn new(ws: &Workspace) -> Self {
        Self {
            revision: ws.manifest().revision,
            undo: ws.undo_label().map(str::to_owned),
            redo: ws.redo_label().map(str::to_owned),
            input: None,
            scope: Scope::One,
            checked: BTreeSet::new(),
            preview: None,
            stale: false,
        }
    }

    pub(super) fn select(&mut self, changed_group: bool) {
        self.preview = None;
        if changed_group {
            self.scope = Scope::One;
            self.checked.clear();
        }
    }

    fn targets(&self, group: &Group, current: usize) -> Vec<ResourceKey> {
        group
            .placements
            .iter()
            .enumerate()
            .filter(|(i, _)| match self.scope {
                Scope::One => *i == current,
                Scope::Selection => self.checked.contains(i),
                Scope::All => true,
            })
            .map(|(_, p)| p.key.clone())
            .collect()
    }

    pub(super) fn toolbar(&self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        ui.horizontal_wrapped(|ui| {
            for (title, label, edit) in [
                (tr("cmd.undo"), self.undo.as_deref(), Edit::Undo),
                (tr("cmd.redo"), self.redo.as_deref(), Edit::Redo),
            ] {
                if ui
                    .add_enabled(label.is_some(), egui::Button::new(title))
                    .on_hover_text(label.unwrap_or_default())
                    .clicked()
                {
                    *action = Some(Action::Edit(edit));
                }
            }
            ui.weak(tr("unique.workspace"));
        });
    }

    pub(super) fn checkbox(&mut self, ui: &mut egui::Ui, i: usize) {
        let mut selected = self.checked.contains(&i);
        if ui
            .checkbox(&mut selected, "")
            .on_hover_text(tr("unique.choose"))
            .changed()
        {
            if selected {
                self.checked.insert(i);
            } else {
                self.checked.remove(&i);
            }
            self.scope = Scope::Selection;
            self.preview = None;
        }
    }

    pub(super) fn form(
        &mut self,
        ui: &mut egui::Ui,
        group: &Group,
        current: usize,
        action: &mut Option<Action>,
    ) {
        let key = &group.placements[current].key;
        ui.separator();
        ui.strong(tr("unique.replace"));
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(tr("unique.copy"))
                .on_hover_text(tr("unique.copy_hint"))
                .clicked()
            {
                self.input = Some(Input::Asset(key.clone()));
                self.preview = None;
            }
            if key.type_id == sdbm(b"tg4h")
                && ui.button(tr("unique.import")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("PNG / DDS", &["png", "dds"])
                    .pick_file()
            {
                self.input = Some(Input::File(path));
                self.preview = None;
            }
        });
        let Some(input) = &self.input else {
            ui.weak(tr("unique.copy_hint"));
            return;
        };
        ui.label(trf("unique.from", &[("source", &input.label())]));
        ui.horizontal_wrapped(|ui| {
            for (scope, label) in [
                (Scope::One, tr("unique.one")),
                (Scope::Selection, tr("unique.selection")),
                (Scope::All, tr("unique.all")),
            ] {
                if ui.selectable_value(&mut self.scope, scope, label).changed() {
                    self.preview = None;
                }
            }
        });
        let targets = self.targets(group, current);
        if targets.is_empty() {
            ui.weak(tr("unique.choose"));
            return;
        }
        if targets.iter().any(|key| !input.accepts(key)) {
            ui.weak(tr("unique.compatible"));
            return;
        }
        let Some(plan) = &self.preview else {
            if ui
                .button(trf("unique.preview", &[("n", &targets.len())]))
                .clicked()
            {
                *action = Some(Action::Preview);
            }
            return;
        };
        let cancel = ui
            .group(|ui| {
                ui.strong(trf(
                    "unique.changes",
                    &[
                        ("n", &plan.targets.len()),
                        ("before", &human_size(plan.before_bytes)),
                        ("after", &human_size(plan.after_bytes)),
                    ],
                ));
                ui.weak(tr("unique.companions"));
                egui::ScrollArea::vertical()
                    .id_salt("replacement-targets")
                    .max_height(120.)
                    .show_rows(ui, ROW_HEIGHT, plan.targets.len(), |ui, range| {
                        for i in range {
                            let name = plan.targets[i].to_string();
                            ui.add(egui::Label::new(&name).truncate())
                                .on_hover_text(name);
                        }
                    });
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr("unique.apply")).clicked() {
                        *action = Some(Action::Edit(Edit::Replace(plan.clone())));
                    }
                    ui.button(tr("status.cancel")).clicked()
                })
                .inner
            })
            .inner;
        if cancel {
            self.preview = None;
        }
    }
}

impl BrowserApp {
    pub(super) fn preview_unique(&mut self) {
        let Some(browser) = &self.unique_assets else {
            return;
        };
        let (Some(editor), Some(s)) = (&browser.editor, &browser.selection) else {
            return;
        };
        let Some(input) = editor.input.clone() else {
            return;
        };
        let revision = editor.revision;
        let catalog = browser.catalog.clone();
        let group = s.group;
        let targets = editor.targets(&catalog.groups[group], s.placement);
        let source = browser.source.clone();
        self.run_task(
            tr("unique.replace").to_owned(),
            Touches::Nothing,
            move || {
                let ws = source.workspace()?.ok_or_else(stale)?;
                if ws.manifest().revision != revision {
                    return Err(stale());
                }
                match input {
                    Input::Asset(k) => catalog.preview(&source.game, &ws, group, &targets, &k),
                    Input::File(p) => catalog.preview_file(&source.game, &ws, group, &targets, &p),
                }
            },
            |app, end| match end {
                Ended::Done(plan) => {
                    if let Some(editor) = app.unique_assets.as_mut().and_then(|b| b.editor.as_mut())
                    {
                        editor.preview = Some(Arc::new(plan));
                    }
                }
                Ended::Failed(error) => app.notify(Level::Error, error),
                Ended::Cancelled => {}
            },
        );
    }

    pub(super) fn edit_unique(&mut self, edit: Edit) {
        let Some(browser) = &self.unique_assets else {
            return;
        };
        let Some(editor) = &browser.editor else {
            return;
        };
        if editor.stale || !browser.source.active(self) {
            return;
        }
        let source = browser.source.clone();
        let revision = editor.revision;
        let title = match &edit {
            Edit::Replace(_) => tr("unique.apply"),
            Edit::Undo => tr("cmd.undo"),
            Edit::Redo => tr("cmd.redo"),
        }
        .to_owned();
        if source.editor_dir.is_none() {
            self.run_task(
                title,
                Touches::Nothing,
                move || {
                    let mut ws = source.workspace()?.ok_or_else(stale)?;
                    let _lock = WorkspaceLock::of(&mut ws, "Doctor Toolkit GUI")?;
                    edit.perform(&source.game, &mut ws, revision)
                },
                |app, end| app.unique_edited(end, false),
            );
        } else if !self.direct {
            self.run_on_workspace(
                title,
                Touches::Nothing,
                move |game, ws| {
                    if let Some(p) = &source.project {
                        checked_project(game, p)?;
                    } else if game.is_database() {
                        checked_snapshot(game)?;
                    }
                    edit.perform(game, ws, revision)
                },
                |app, end| app.unique_edited(end, true),
            );
        }
    }

    fn unique_edited(&mut self, end: Ended<()>, in_editor: bool) {
        match end {
            Ended::Done(()) => {
                if in_editor {
                    self.after_edit(None);
                    self.check_stale();
                }
                self.notify(Level::Info, tr("unique.saved").to_owned());
                if let Some(browser) = &mut self.unique_assets {
                    if let Some(editor) = &mut browser.editor {
                        editor.stale = true;
                        editor.preview = None;
                    }
                    let source = browser.source.clone();
                    let previous = browser.previous();
                    self.load_unique_assets(source, previous);
                }
            }
            Ended::Failed(error) => self.notify(Level::Error, error),
            Ended::Cancelled => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{Fixture, fixture};
    use doctor_toolkit::asset_db::Database;
    use doctor_toolkit::project::{NewDocument, create_document};
    use doctor_toolkit::resource::texture::Texture;
    use doctor_toolkit::testing as mini;

    fn image(f: &Fixture) -> PathBuf {
        let path = f.base.join("red.png");
        let texture =
            Texture::from_data(&mini::texture_header().to_bytes().unwrap(), vec![0xff; 8]).unwrap();
        std::fs::write(&path, texture.to_png(0).unwrap()).unwrap();
        path
    }

    fn preview(f: &mut Fixture, path: PathBuf) -> Arc<Replacement> {
        let browser = f.app.unique_assets.as_mut().expect("browser");
        browser.query = format!("tg4h {:08x}", mini::TEXTURE_HASH);
        browser.filter();
        browser.select(browser.shown[0], 0);
        let editor = browser.editor.as_mut().expect("editable workspace");
        editor.input = Some(Input::File(path));
        f.app.preview_unique();
        f.wait();
        let browser = f.app.unique_assets.as_ref().unwrap();
        browser
            .editor
            .as_ref()
            .unwrap()
            .preview
            .clone()
            .unwrap_or_else(|| panic!("{}", f.app.status))
    }

    #[test]
    fn unique_assets_native_apply_and_undo_preserve_source() {
        let mut f = fixture("unique-native-edit");
        let game = f.app.game.clone().unwrap();
        let file = f.game_dir().join("gf2/level.str");
        let original = std::fs::read(&file).unwrap();
        f.app.direct = false;
        f.app.open_unique_assets(game, None);
        let path = image(&f);
        let plan = preview(&mut f, path);
        assert_eq!(plan.targets.len(), 1);
        assert_eq!(f.app.history_place().0, 0);
        f.frame();
        f.app.edit_unique(Edit::Replace(plan));
        f.wait();
        assert_eq!(f.app.history_place().0, 1, "{}", f.app.status);
        f.app.edit_unique(Edit::Undo);
        f.wait();
        assert_eq!(f.app.history_place().0, 0);
        assert_eq!(std::fs::read(&file).unwrap(), original);
    }

    #[test]
    fn active_database_catalog_uses_document_history_and_resource_positions() {
        let mut f = fixture("unique-db-active");
        let game = f.app.game.clone().unwrap();
        let db = Database::build(&game, &f.base.join("db")).unwrap();
        let packed = Arc::new(GameInstance::from_database(db));
        let root = f.base.join("project");
        let project = Arc::new(
            create_document(
                &packed,
                &root,
                &NewDocument {
                    name: "Offline".into(),
                    ..Default::default()
                },
            )
            .unwrap(),
        );
        f.app.open_document(root, &f.ctx);
        f.wait();
        let source = f.app.game.clone().unwrap();
        f.app.open_unique_assets(source.clone(), None);
        f.wait();
        let browser = f.app.unique_assets.as_ref().unwrap();
        assert_eq!(browser.source.editor_dir, project.workspace_dir());
        for resource in [mini::MESH, mini::TEX_HEADER] {
            let at = f.at(mini::LEVEL, resource);
            let browser = f.app.unique_assets.as_ref().unwrap();
            let key = browser
                .nav
                .key(browser.nav.locate(at.stream, at.resource).unwrap());
            let group = &browser.catalog.groups[browser.catalog.group_for(&key).unwrap()];
            let pos = browser.location(&group.placements[0]).unwrap();
            assert_eq!(pos, at);
            f.app.open_resource_tab(pos);
            f.app.apply_dock_ops();
            f.frame();
        }
        let file = image(&f);
        let plan = preview(&mut f, file);
        f.app.edit_unique(Edit::Replace(plan));
        f.wait();
        assert_eq!(f.app.history_place().0, 1, "{}", f.app.status);
        // The separate reader in the database inspector uses the very same
        // editor lock, even after it was acquired by the first replacement.
        f.app.open_unique_assets(packed.clone(), Some(project));
        f.wait();
        f.app.edit_unique(Edit::Undo);
        f.wait();
        assert_eq!(f.app.history_place().0, 0, "{}", f.app.status);
        f.app.redo();
        f.frame();
        assert!(
            f.app
                .unique_assets
                .as_ref()
                .unwrap()
                .editor
                .as_ref()
                .unwrap()
                .stale
        );
        f.app.close_document(&f.ctx);
        f.frame();
        assert!(f.app.unique_assets.is_none());
        packed.database().unwrap().verify().unwrap();
    }

    #[test]
    fn unique_assets_project_edits_are_atomic_and_isolated() {
        let mut f = fixture("unique-db-edit");
        let active = f.base.join("active");
        f.app.new_document(&active, false, &f.ctx).unwrap();
        let draft = f.type_in_tab("pending");
        let dir = f.game_dir();
        for other in ["second", "third"] {
            std::fs::copy(
                dir.join("gf2/level.str"),
                dir.join(format!("gf2/{other}.str")),
            )
            .unwrap();
        }
        let game = GameInstance::open(&dir).unwrap();
        let db = Database::build(&game, &f.base.join("db")).unwrap();
        let packed = Arc::new(GameInstance::from_database(db));
        let project = Arc::new(
            create_document(
                &packed,
                &f.base.join("offline"),
                &NewDocument {
                    name: "Offline".to_owned(),
                    ..Default::default()
                },
            )
            .unwrap(),
        );
        f.app
            .open_unique_assets(packed.clone(), Some(project.clone()));
        let path = image(&f);
        let one = preview(&mut f, path);
        assert_eq!(one.targets.len(), 1);
        let browser = f.app.unique_assets.as_mut().unwrap();
        let editor = browser.editor.as_mut().unwrap();
        editor.checked.extend([0, 2]);
        editor.scope = Scope::Selection;
        let group = &browser.catalog.groups[browser.shown[0]];
        assert_eq!(editor.targets(group, 0).len(), 2);
        editor.scope = Scope::All;
        assert_eq!(editor.targets(group, 0).len(), 3);
        editor.scope = Scope::Selection;
        f.app.preview_unique();
        let plan = f
            .app
            .unique_assets
            .as_ref()
            .unwrap()
            .editor
            .as_ref()
            .unwrap()
            .preview
            .clone()
            .unwrap();
        assert_eq!(plan.targets.len(), 2);
        let ws = || project.workspace(&packed).unwrap();
        assert_eq!(ws().head(), 0);
        f.frame();
        f.app.edit_unique(Edit::Replace(plan.clone()));
        f.wait();
        assert_eq!(ws().head(), 1, "{}", f.app.status);
        assert!(plan.targets.iter().all(|k| ws().change(k).is_some()));
        assert!(plan.apply(&packed, &mut ws()).is_err());
        f.app.edit_unique(Edit::Undo);
        f.wait();
        assert_eq!(ws().head(), 0, "{}", f.app.status);
        assert_eq!(ws().len(), 0);
        f.app.edit_unique(Edit::Redo);
        f.wait();
        assert_eq!(ws().head(), 1);
        assert!(f.unsaved(draft));
        assert_eq!(f.app.project_root().as_ref(), Some(&active));
        assert_eq!(f.app.history_place().0, 0);
        packed.database().unwrap().verify().unwrap();
    }
}
