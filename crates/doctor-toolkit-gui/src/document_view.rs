//! A resource as a document (`doctor_toolkit::resource::doc`): what the
//! files of a project hold, `document` prints and the MCP tool
//! `resource_document` gives. The values are edited in fields or as text;
//! Apply records the difference as one operation (`doc::ops::change`), in
//! every copy of the resource unless "This stream only" is set.

use std::any::Any;

use doctor_toolkit::import::file::FileTarget;
use doctor_toolkit::resource::doc::{self, Tree, TreeEdit, ops};
use doctor_toolkit::resource::material::TYPE_MATERIAL;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use crate::views::RecoveryEdit;
use crate::views::{
    Carried, ResourceViewer, ViewAction, ViewContext, ViewEntry, ViewSource, merge,
};

pub const VIEW: ViewEntry = ViewEntry {
    id: "document",
    load,
};

fn load(source: &mut ViewSource<'_>) -> Option<Box<dyn ResourceViewer>> {
    if !doc::is_supported(source.type_id) {
        return None;
    }
    let tree = source
        .data(source.index)
        .and_then(|data| ops::tree(source.type_id, &data).map_err(|e| e.to_string()));
    Some(Box::new(DocumentView::new(
        tree,
        source.type_id,
        (source.stream_index, source.index),
    )))
}

pub struct DocumentView {
    /// The document as it is recorded.
    base: Result<Tree, String>,
    /// ... and as it is edited.
    mine: Tree,
    /// The text, while the document is edited as text.
    text: Option<String>,
    type_id: u32,
    at: (usize, usize),
    /// Apply changes only this resource, not every copy of it.
    this_stream_only: bool,
    reading: crate::reading::Reading,
}

/// An edit of the fields, made after they are drawn.
enum Step {
    Set(TreeEdit),
    /// The model file for the mesh at this path.
    Model(String),
}

impl DocumentView {
    pub fn new(base: Result<Tree, String>, type_id: u32, at: (usize, usize)) -> Self {
        Self {
            mine: base.clone().unwrap_or(Tree::Null),
            base,
            text: None,
            type_id,
            at,
            this_stream_only: false,
            reading: Default::default(),
        }
    }

    /// The document as it is typed; the error says why the text is not one.
    fn edited(&self) -> Result<Tree, String> {
        match &self.text {
            Some(text) => Tree::parse(text.as_bytes()).map_err(|e| e.to_string()),
            None => Ok(self.mine.clone()),
        }
    }

    pub fn edits(&self) -> Result<Vec<TreeEdit>, String> {
        let base = self.base.as_ref()?;
        Ok(base.diff(&self.edited()?))
    }

    /// The action that records the edits.
    pub fn apply(&self) -> Option<ViewAction> {
        let edits = self.edits().ok().filter(|e| !e.is_empty())?;
        let (stream, resource) = self.at;
        let all_copies = !self.this_stream_only;
        Some(ViewAction::Apply {
            label: tr("resource_document.edit_label").to_owned(),
            run: Box::new(move |game, ws| {
                let target = FileTarget::game(game, stream, resource)?;
                ops::change(
                    game,
                    ws,
                    target,
                    ops::Change::Edits(&edits),
                    all_copies,
                    None,
                )
                .map(|_| ())
            }),
        })
    }

    fn fields(&mut self, ui: &mut egui::Ui) {
        let mut steps = Vec::new();
        if let Tree::Object(fields) = &mut self.mine {
            for (name, value) in fields {
                node(ui, name, value, name, &mut steps);
            }
        }
        for step in steps {
            let edit = match step {
                Step::Set(edit) => edit,
                Step::Model(path) => {
                    let Some(file) = rfd::FileDialog::new()
                        .add_filter(
                            tr("resource_document.model_files"),
                            &["glb", "gltf", "obj", "fbx"],
                        )
                        .pick_file()
                    else {
                        continue;
                    };
                    TreeEdit {
                        path,
                        value: Some(Tree::Text(file.display().to_string())),
                    }
                }
            };
            // The path was just drawn.
            let _ = self.mine.edit(&edit);
        }
    }
}

/// Names of fields whose three or four numbers are a colour.
fn is_colour(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("colour") || name.contains("color") || name.contains("tint")
}

/// Colours from 0 to 255 instead of 0 to 1.
fn whole_colours(numbers: &[f32]) -> bool {
    numbers.iter().take(3).any(|v| *v > 8.0)
}

fn number(value: f32) -> Tree {
    Tree::of(&doc::tree::Real(value)).unwrap_or(Tree::Null)
}

/// The field of one plain value.
fn plain(ui: &mut egui::Ui, path: &str, value: &mut Tree) {
    match value {
        Tree::Null => {
            ui.weak("-");
        }
        Tree::Bool(b) => {
            ui.checkbox(b, "");
        }
        Tree::Number(n) => {
            let whole = n.as_i64();
            if let (Some(mut v), true) = (whole, n.is_i64() || n.is_u64()) {
                // A whole number may be meant as 1.0: the field takes both.
                let mut shown = v as f64;
                let speed = (shown.abs() * 0.005).max(0.01);
                let field = egui::DragValue::new(&mut shown).speed(speed);
                if ui.add(field.max_decimals(4)).changed() {
                    if shown.fract() == 0.0 {
                        v = shown as i64;
                        *value = Tree::Number(v.into());
                    } else {
                        *value = number(shown as f32);
                    }
                }
            } else {
                let mut v = n.as_f64().unwrap_or(0.0);
                let speed = (v.abs() * 0.005).max(0.001);
                if ui
                    .add(egui::DragValue::new(&mut v).speed(speed).max_decimals(5))
                    .changed()
                {
                    *value = number(v as f32);
                }
            }
        }
        Tree::Text(text) => {
            let width = (text.len() as f32 * 9.0 + 12.0).clamp(80.0, 420.0);
            ui.add(
                doctor_toolkit_mods::theme::line_edit(text)
                    .id_salt(("document text", path))
                    .font(egui::TextStyle::Monospace)
                    .desired_width(width),
            );
        }
        Tree::List(_) | Tree::Object(_) => {}
    }
}

fn is_plain(tree: &Tree) -> bool {
    !matches!(tree, Tree::List(_) | Tree::Object(_))
}

/// What an item of a list is called: its name or type.
fn title(at: usize, item: &Tree) -> String {
    let word = ["name", "type", "kind"]
        .into_iter()
        .find_map(|k| item.field(k).and_then(Tree::text));
    match word {
        Some(word) => format!("{at}  {word}"),
        None => at.to_string(),
    }
}

/// Draws the value `name` at `path` with everything below it.
fn node(ui: &mut egui::Ui, name: &str, value: &mut Tree, path: &str, steps: &mut Vec<Step>) {
    match value {
        Tree::List(items) if items.iter().all(is_plain) && items.len() <= 8 => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(name).monospace());
                let numbers: Option<Vec<f32>> =
                    items.iter().map(|i| i.number().map(|n| n as f32)).collect();
                if let Some(numbers) = numbers.filter(|n| (3..=4).contains(&n.len()))
                    && is_colour(name)
                {
                    let scale = if whole_colours(&numbers) { 255.0 } else { 1.0 };
                    let mut rgb = [0, 1, 2].map(|i| numbers[i] / scale);
                    if ui.color_edit_button_rgb(&mut rgb).changed() {
                        for (item, v) in items.iter_mut().zip(rgb) {
                            *item = number(v * scale);
                        }
                    }
                }
                for (i, item) in items.iter_mut().enumerate() {
                    plain(ui, &format!("{path}/{i}"), item);
                }
            });
        }
        Tree::List(items) => {
            let count = items.len();
            let title_text = format!("{name}  ({count})");
            egui::CollapsingHeader::new(RichText::new(title_text).monospace())
                .id_salt(("document", path))
                .default_open(count <= 12 && !path.contains('/'))
                .show(ui, |ui| {
                    for (i, item) in items.iter_mut().enumerate() {
                        let below = format!("{path}/{i}");
                        let name = title(i, item);
                        if is_plain(item) {
                            ui.horizontal(|ui| {
                                ui.monospace(&name);
                                plain(ui, &below, item);
                            });
                            continue;
                        }
                        ui.horizontal_top(|ui| {
                            ui.menu_button("…", |ui| {
                                if ui.button(tr("resource_document.copy_item")).clicked() {
                                    steps.push(Step::Set(TreeEdit {
                                        path: format!("{path}/-"),
                                        value: Some(item.clone()),
                                    }));
                                    ui.close();
                                }
                                if ui.button(tr("resource_document.remove_item")).clicked() {
                                    steps.push(Step::Set(TreeEdit::remove(&below)));
                                    ui.close();
                                }
                            });
                            ui.vertical(|ui| node(ui, &name, item, &below, steps));
                        });
                    }
                });
        }
        Tree::Object(fields) => {
            let mesh = fields
                .iter()
                .any(|(n, v)| n == "type" && v.text() == Some("mesh"));
            egui::CollapsingHeader::new(RichText::new(name).monospace())
                .id_salt(("document", path))
                .default_open(!path.contains('/'))
                .show(ui, |ui| {
                    for (name, value) in fields.iter_mut() {
                        node(ui, name, value, &format!("{path}/{name}"), steps);
                    }
                    if mesh
                        && ui
                            .button(tr("resource_document.model"))
                            .on_hover_text(tr("resource_document.model_hint"))
                            .clicked()
                    {
                        steps.push(Step::Model(format!("{path}/model")));
                    }
                });
        }
        value => {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).monospace());
                plain(ui, path, value);
            });
        }
    }
}

impl ResourceViewer for DocumentView {
    fn show(&mut self, ui: &mut egui::Ui, _cx: &mut ViewContext<'_>) -> Option<ViewAction> {
        if let Err(error) = &self.base {
            ui.label(RichText::new(trf("resource_document.none", &[("error", error)])).weak());
            return None;
        }
        let edits = self.edits();
        let count = edits.as_ref().map_or(0, Vec::len);
        let mut action = None;
        egui::CollapsingHeader::new(RichText::new(tr("resource_document.title")).strong())
            .id_salt("document of the resource")
            // The parameters of a material have their own fields above.
            .default_open(self.type_id != TYPE_MATERIAL || count > 0)
            .show(ui, |ui| {
                ui.label(RichText::new(tr("resource_document.hint")).weak().small());
                ui.horizontal_wrapped(|ui| {
                    let apply =
                        egui::Button::new(trf("resource_document.apply", &[("count", &count)]));
                    if ui
                        .add_enabled(count > 0, apply)
                        .on_hover_text(tr("resource_document.apply_hint"))
                        .clicked()
                    {
                        action = self.apply();
                    }
                    let unsaved = self.has_unsaved_edits();
                    if ui
                        .add_enabled(unsaved, egui::Button::new(tr("text.discard")))
                        .clicked()
                    {
                        self.mine = self.base.clone().unwrap_or(Tree::Null);
                        if self.text.is_some() {
                            self.text = Some(self.mine.to_text());
                        }
                    }
                    let mut as_text = self.text.is_some();
                    let readable = edits.is_ok();
                    if ui
                        .add_enabled(
                            readable,
                            egui::Checkbox::new(&mut as_text, tr("resource_document.as_text")),
                        )
                        .changed()
                    {
                        if let Ok(tree) = self.edited() {
                            self.mine = tree;
                        }
                        self.text = as_text.then(|| self.mine.to_text());
                    }
                    ui.checkbox(&mut self.this_stream_only, tr("material.this_stream_only"))
                        .on_hover_text(tr("resource_document.this_stream_only_hint"));
                });
                if let Err(error) = &edits {
                    ui.colored_label(ui.visuals().warn_fg_color, error);
                }
                match &mut self.text {
                    Some(text) => {
                        self.reading.edit(
                            ui,
                            egui::TextEdit::multiline(text)
                                .id_salt("document as text")
                                .code_editor()
                                .desired_rows(16)
                                .desired_width(f32::INFINITY),
                            None,
                        );
                    }
                    None => self.fields(ui),
                }
            });
        action
    }

    fn has_unsaved_edits(&self) -> bool {
        self.base.is_ok() && self.edits().map_or(true, |e| !e.is_empty())
    }

    fn reading(&self) -> Option<crate::reading::Reading> {
        self.text.as_ref().map(|_| self.reading.clone())
    }

    fn resume_reading(&mut self, place: crate::reading::Reading) {
        if self.base.is_ok() && self.text.is_none() {
            self.text = Some(self.mine.to_text());
        }
        self.reading = place.resume();
    }

    fn recovery_edit(&self) -> Option<RecoveryEdit> {
        self.has_unsaved_edits().then(|| {
            RecoveryEdit::Document(self.text.clone().unwrap_or_else(|| self.mine.to_text()))
        })
    }

    fn recovery_compare(&self, edit: &RecoveryEdit) -> Option<(String, bool)> {
        let RecoveryEdit::Document(_) = edit else {
            return None;
        };
        Some((self.base.as_ref().ok()?.to_text(), true))
    }

    fn recover(&mut self, edit: &RecoveryEdit) -> bool {
        let RecoveryEdit::Document(text) = edit else {
            return false;
        };
        // Keep incomplete text verbatim. Save still runs the normal validation.
        self.text = Some(text.clone());
        self.this_stream_only = true;
        true
    }

    fn draft(&self) -> Option<Box<dyn Any>> {
        let base = self.base.clone().ok()?;
        self.has_unsaved_edits()
            .then(|| Box::new((base, self.mine.clone(), self.text.clone())) as Box<dyn Any>)
    }

    fn restore_draft(&mut self, draft: Box<dyn Any>) -> Carried {
        let mut carried = Carried::default();
        let (Ok(draft), Ok(now)) = (
            draft.downcast::<(Tree, Tree, Option<String>)>(),
            self.base.clone(),
        ) else {
            return carried;
        };
        let (base, mine, text) = *draft;
        let mine = match &text {
            Some(text) => match Tree::parse(text.as_bytes()) {
                Ok(tree) => tree,
                // Half a text: it is all there is of the edits.
                Err(_) => {
                    if base != now {
                        carried.conflicts.push(tr("draft.whole").to_owned());
                    }
                    self.text = Some(text.clone());
                    return carried;
                }
            },
            None => mine,
        };
        for edit in base.diff(&mine) {
            let (before, here) = (base.at(&edit.path).cloned(), now.at(&edit.path).cloned());
            let (value, conflict) = merge(&before, &edit.value, &here);
            if value == here {
                continue;
            }
            let shown = || match &edit.value {
                Some(value) => format!("{}: {}", edit.path, value.to_text().trim_end()),
                None => edit.path.clone(),
            };
            if self.mine.edit(&edit).is_err() {
                carried.lost.push(shown());
            } else if conflict {
                carried.conflicts.push(match &here {
                    Some(here) => format!("{}: {}", edit.path, here.to_text().trim_end()),
                    None => edit.path.clone(),
                });
            }
        }
        if text.is_some() {
            self.text = Some(self.mine.to_text());
        }
        carried
    }

    fn save_draft(&mut self) -> Result<Vec<ViewAction>, String> {
        self.edits()?;
        Ok(self.apply().into_iter().collect())
    }

    fn depends_on_others(&self) -> bool {
        false
    }

    fn state(&self) -> Option<Box<dyn Any>> {
        Some(Box::new((self.this_stream_only, self.text.is_some())))
    }

    fn restore(&mut self, state: Box<dyn Any>) {
        if let Ok(state) = state.downcast::<(bool, bool)>() {
            self.this_stream_only = state.0;
            if state.1 && self.base.is_ok() {
                self.text = Some(self.mine.to_text());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::testing as mini;

    fn view_of(data: &[u8]) -> DocumentView {
        let tree = ops::tree(TYPE_MATERIAL, data).map_err(|e| e.to_string());
        DocumentView::new(tree, TYPE_MATERIAL, (0, mini::MATERIAL))
    }

    fn set(view: &mut DocumentView, edit: &str) {
        view.mine.edit(&TreeEdit::parse(edit).unwrap()).unwrap();
    }

    #[test]
    fn fields_and_text_give_the_same_edits() {
        let data = mini::material(mini::MATERIAL_NAME, mini::TEXTURE_HASH);
        let mut view = view_of(&data);
        assert!(!view.has_unsaved_edits() && view.apply().is_none());
        set(&mut view, "params/g_Color/value=[0, 1, 0, 1]");
        let edits = view.edits().unwrap();
        assert_eq!(edits.len(), 1);
        assert!(edits[0].path.ends_with("/value"), "{}", edits[0].path);
        view.text = Some(view.mine.to_text());
        assert_eq!(view.edits().unwrap(), edits);
        // Half a text is unsaved and cannot be saved.
        view.text = Some("{".into());
        assert!(view.has_unsaved_edits() && view.save_draft().is_err());
    }

    #[test]
    fn a_draft_goes_on_the_new_version() {
        let data = mini::material(mini::MATERIAL_NAME, mini::TEXTURE_HASH);
        let mut view = view_of(&data);
        set(&mut view, "params/g_Color/value=[0, 1, 0, 1]");
        let change = |edit: &str| {
            let edit = TreeEdit::parse(edit).unwrap();
            doc::edit(TYPE_MATERIAL, &data, &[edit], &doc::NoFiles).unwrap()
        };
        let mut other = view_of(&change("alpha_test=true"));
        assert!(other.restore_draft(view.draft().unwrap()).is_whole());
        assert_eq!(other.edits().unwrap(), view.edits().unwrap());
        let mut saved = view_of(&change("params/g_Color/value=[0, 1, 0, 1]"));
        assert!(saved.restore_draft(view.draft().unwrap()).is_whole());
        assert!(!saved.has_unsaved_edits());
        let mut both = view_of(&change("params/g_Color/value=[1, 1, 0, 1]"));
        assert_eq!(both.restore_draft(view.draft().unwrap()).conflicts.len(), 1);
        assert_eq!(both.edits().unwrap(), view.edits().unwrap());
    }

    #[test]
    fn recovery_preserves_incomplete_text_and_save_validation() {
        let data = mini::material(mini::MATERIAL_NAME, mini::TEXTURE_HASH);
        let mut view = view_of(&data);
        view.text = Some("{".into());
        let edit = view.recovery_edit().unwrap();
        let mut fresh = view_of(&data);
        assert!(fresh.recover(&edit));
        assert_eq!(fresh.text.as_deref(), Some("{"));
        assert!(fresh.save_draft().is_err());
    }
}
