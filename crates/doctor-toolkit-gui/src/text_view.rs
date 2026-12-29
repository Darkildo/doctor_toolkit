//! Editor for localised string tables (`lh2`).

use std::any::Any;

use doctor_toolkit::game::StreamFile;
use doctor_toolkit::hash::sdbm;
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::text::{StringEdit, column_names};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;
use egui_extras::{Column, TableBuilder};

use crate::views::RecoveryEdit;
use crate::views::{Carried, ViewAction, merge};

const LH2: u32 = sdbm(b"lh2");
const ROW_HEIGHT: f32 = 20.0;

pub struct TextView {
    table: Result<StringTable, String>,
    /// The table as saved (in the workspace or the game): edits are counted against it.
    saved: Option<StringTable>,
    /// The game's original when the saved table is an edited version.
    game_original: Option<StringTable>,
    filter: String,
    rows: Vec<usize>,
    language: usize,
    /// Show only rows that differ from the game's original.
    changed_only: bool,
    /// The "Add string" form.
    new_name: String,
    new_text: String,
    new_everywhere: bool,
    /// Texts of single languages for the new string: (language code, text).
    new_translations: Vec<(String, String)>,
    /// Save gives the changed entries their text in every table and
    /// language of the game, not only here (stage 103).
    pub save_everywhere: bool,
    reading: crate::reading::Reading,
}

/// What the user asked the editor to do.
pub enum TextAction {
    Save(StringTable),
    /// Add a string with this name and text to this table, or to the tables
    /// of every language.
    AddString {
        name: String,
        text: String,
        everywhere: bool,
        translations: Vec<(String, String)>,
    },
    /// Make these edits in every table.
    SaveEverywhere(Vec<StringEdit>),
}

const CHANGED: egui::Color32 = crate::changes_view::PENDING;

/// The texts of entry `hash` in every column of `table`.
fn row(table: &StringTable, hash: u32) -> Option<Vec<String>> {
    let at = table.find(hash)?;
    table.strings.iter().map(|c| c.get(at).cloned()).collect()
}

/// Gives `table` entry `hash` with these texts, or takes the entry out.
fn set_row(table: &mut StringTable, hash: u32, texts: Option<Vec<String>>) {
    match (table.hashes.binary_search(&hash), texts) {
        (Ok(at), Some(texts)) => {
            for (column, text) in table.strings.iter_mut().zip(texts) {
                column[at] = text;
            }
        }
        (Err(at), Some(mut texts)) => {
            table.hashes.insert(at, hash);
            texts.resize(table.strings.len(), String::new());
            for (column, text) in table.strings.iter_mut().zip(texts) {
                column.insert(at, text);
            }
        }
        (Ok(at), None) => {
            table.hashes.remove(at);
            for column in &mut table.strings {
                column.remove(at);
            }
        }
        (Err(_), None) => {}
    }
}

/// How many texts of `a` differ from `b`, with entries only one of them has.
fn differences(a: &StringTable, b: &StringTable) -> usize {
    if a.hashes == b.hashes {
        return a
            .strings
            .iter()
            .zip(&b.strings)
            .map(|(a, b)| a.iter().zip(b).filter(|(x, y)| x != y).count())
            .sum();
    }
    let mut count = b.hashes.iter().filter(|h| a.find(**h).is_none()).count();
    for (i, &hash) in a.hashes.iter().enumerate() {
        count += match b.find(hash) {
            Some(j) => (a.strings.iter().zip(&b.strings))
                .filter(|(a, b)| a.get(i) != b.get(j))
                .count(),
            None => 1,
        };
    }
    count
}

/// Edits that are not saved: the table they were made on and the table as
/// edited.
struct Draft {
    base: StringTable,
    mine: StringTable,
}

/// The place in the table and the "Add string" form, kept across reloads.
struct Kept {
    filter: String,
    language: usize,
    changed_only: bool,
    save_everywhere: bool,
    new_name: String,
    new_text: String,
    new_everywhere: bool,
    new_translations: Vec<(String, String)>,
}

impl TextView {
    /// Loads resource `index` if it is a string table.
    pub fn load(stream: &StreamFile, index: usize) -> Option<Self> {
        if stream.layout().resources[index].header.type_id != LH2 {
            return None;
        }
        let table = stream
            .resource_data(index)
            .and_then(|data| StringTable::parse(&data))
            .map_err(|e| e.to_string());
        Some(Self::from_table(table, None))
    }

    /// Opens a table; `game_original` is set when `table` is an edited version.
    pub fn from_table(
        table: Result<StringTable, String>,
        game_original: Option<StringTable>,
    ) -> Self {
        let saved = table.as_ref().ok().cloned();
        let rows = table
            .as_ref()
            .map(|t| (0..t.hashes.len()).collect())
            .unwrap_or_default();
        Self {
            table,
            saved,
            game_original,
            filter: String::new(),
            rows,
            language: 0,
            changed_only: false,
            new_name: String::new(),
            new_text: String::new(),
            new_everywhere: true,
            new_translations: Vec::new(),
            save_everywhere: false,
            reading: Default::default(),
        }
    }

    /// Whether the editor holds edits that are not saved yet.
    pub fn has_unsaved_edits(&self) -> bool {
        matches!((&self.table, &self.saved), (Ok(t), Some(s)) if t != s)
    }

    /// The game's original text of `entry` in the current language, when it differs.
    fn original_text(&self, entry: usize) -> Option<&str> {
        let table = self.table.as_ref().ok()?;
        let original = self.game_original.as_ref()?;
        let row = original.find(table.hashes[entry])?;
        let text = original.strings.get(self.language)?.get(row)?;
        (Some(text) != table.strings[self.language].get(entry)).then_some(text.as_str())
    }

    /// The entries whose text differs from the saved table: (hash, text),
    /// the text of the shown language first.
    pub fn changed_entries(&self) -> Vec<(u32, String)> {
        let (Ok(table), Some(saved)) = (&self.table, &self.saved) else {
            return Vec::new();
        };
        let mut out: Vec<(u32, String)> = Vec::new();
        let columns = std::iter::once(self.language)
            .chain((0..table.strings.len()).filter(|&c| c != self.language));
        for c in columns {
            let (Some(new), Some(old)) = (table.strings.get(c), saved.strings.get(c)) else {
                continue;
            };
            for (n, &hash) in new.iter().zip(&table.hashes) {
                let before = saved.find(hash).and_then(|i| old.get(i));
                if before != Some(n) && !out.iter().any(|(h, _)| *h == hash) {
                    out.push((hash, n.clone()));
                }
            }
        }
        out
    }

    /// The changed entries as edits of every table: the new text goes into
    /// every language, unless the entry was given different texts in several
    /// languages; then each of them gets its own and the others stay.
    pub fn everywhere_edits(&self) -> Vec<StringEdit> {
        let (Ok(table), Some(saved)) = (&self.table, &self.saved) else {
            return Vec::new();
        };
        let names = column_names(table);
        let mut out = Vec::new();
        for (hash, text) in self.changed_entries() {
            let Some(at) = table.find(hash) else { continue };
            let changed: Vec<usize> = (0..table.strings.len())
                .filter(|&c| {
                    let old = saved.strings.get(c).and_then(|s| s.get(at));
                    old != Some(&table.strings[c][at])
                })
                .collect();
            if changed.iter().all(|&c| table.strings[c][at] == text) {
                out.push(StringEdit {
                    hash,
                    text,
                    language: None,
                });
            } else {
                out.extend(changed.into_iter().map(|c| StringEdit {
                    hash,
                    text: table.strings[c][at].clone(),
                    language: Some(names[c].clone()),
                }));
            }
        }
        out
    }

    /// Puts `text` into the entry `hash` of the shown language (tests).
    #[cfg(test)]
    pub fn set_text(&mut self, hash: u32, text: &str) -> bool {
        let Ok(table) = &mut self.table else {
            return false;
        };
        match table.find(hash) {
            Some(at) => {
                table.strings[self.language][at] = text.to_owned();
                true
            }
            None => false,
        }
    }

    /// The text of entry `hash` in the shown language (tests).
    #[cfg(test)]
    pub fn text(&self, hash: u32) -> Option<&str> {
        let table = self.table.as_ref().ok()?;
        let at = table.find(hash)?;
        Some(table.strings[self.language][at].as_str())
    }

    /// Puts the edits of `draft` on this version of the table, entry by
    /// entry: an edit of a text changed elsewhere stays and is named.
    fn merge(&mut self, draft: Draft) -> Carried {
        let Draft { base, mine } = draft;
        let mut carried = Carried::default();
        let (Ok(table), Some(saved)) = (&mut self.table, &self.saved) else {
            for (hash, texts) in mine.hashes.iter().map(|&h| (h, row(&mine, h))) {
                if row(&base, hash) != texts {
                    let text = texts.unwrap_or_default().join(" / ");
                    carried.lost.push(format!("{hash:08x}: {text}"));
                }
            }
            return carried;
        };
        let mut hashes = mine.hashes.clone();
        hashes.extend(base.hashes.iter().filter(|h| mine.find(**h).is_none()));
        for hash in hashes {
            let (b, m, n) = (row(&base, hash), row(&mine, hash), row(saved, hash));
            if m == b || m == n {
                continue;
            }
            match (b, m, n) {
                (Some(b), Some(m), Some(n)) if b.len() == m.len() && n.len() == m.len() => {
                    let mut texts = Vec::with_capacity(m.len());
                    let mut both = false;
                    for ((b, m), n) in b.iter().zip(&m).zip(&n) {
                        let (text, conflict) = merge(b, m, n);
                        both |= conflict;
                        texts.push(text);
                    }
                    if both {
                        let now = n.get(self.language).or(n.first()).cloned();
                        carried
                            .conflicts
                            .push(format!("{hash:08x}: {}", now.unwrap_or_default()));
                    }
                    set_row(table, hash, Some(texts));
                }
                // The entry was removed since.
                (Some(_), Some(m), None) => {
                    carried.lost.push(format!("{hash:08x}: {}", m.join(" / ")));
                }
                (b, m, n) => {
                    if b != n {
                        carried.conflicts.push(format!("{hash:08x}"));
                    }
                    set_row(table, hash, m);
                }
            }
        }
        self.refilter();
        carried
    }

    fn refilter(&mut self) {
        let Ok(table) = &self.table else { return };
        let needle = self.filter.to_lowercase();
        let column = &table.strings[self.language];
        let rows: Vec<usize> = (0..table.hashes.len())
            .filter(|&i| {
                needle.is_empty()
                    || column[i].to_lowercase().contains(&needle)
                    || format!("{:08x}", table.hashes[i]).contains(&needle)
            })
            .collect();
        self.rows = if self.changed_only {
            rows.into_iter()
                .filter(|&i| self.original_text(i).is_some())
                .collect()
        } else {
            rows
        };
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<TextAction> {
        let table = match &mut self.table {
            Ok(table) => table,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error.as_str());
                return None;
            }
        };
        let mut action = None;
        let mut refilter = false;
        let languages: Vec<String> = if table.languages.is_empty() {
            (0..table.strings.len())
                .map(|i| trf("text.column", &[("index", &i)]))
                .collect()
        } else {
            table.languages.clone()
        };
        let changed = self.saved.as_ref().map_or(0, |s| differences(table, s));
        // The table was replaced: its rows are other rows.
        let mut replaced = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(trn("count.strings", table.hashes.len() as u64, &[]));
            if languages.len() > 1 {
                egui::ComboBox::from_id_salt("lh2-language")
                    .selected_text(&languages[self.language])
                    .show_ui(ui, |ui| {
                        for (i, name) in languages.iter().enumerate() {
                            refilter |= ui.selectable_value(&mut self.language, i, name).changed();
                        }
                    });
            }
            refilter |= ui
                .add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                        .hint_text(tr("text.search"))
                        .desired_width(160.0),
                )
                .changed();
            let save = egui::Button::new(trn("text.save_changes", changed as u64, &[]));
            if ui
                .add_enabled(changed > 0, save)
                .on_hover_text(tr("text.save_hint"))
                .clicked()
            {
                action = Some(TextAction::Save(table.clone()));
            }
            ui.checkbox(&mut self.save_everywhere, tr("text.save_everywhere"))
                .on_hover_text(tr("text.save_everywhere_hint"));
            if ui
                .add_enabled(changed > 0, egui::Button::new(tr("text.discard")))
                .on_hover_text(tr("text.discard_hint"))
                .clicked()
                && let Some(saved) = &self.saved
            {
                *table = saved.clone();
                replaced = true;
            }
            if let Some(original) = &self.game_original {
                let edited = differences(table, original);
                ui.label(
                    RichText::new(trn("text.differ", edited as u64, &[]))
                        .color(crate::app::theme::edited(ui)),
                );
                refilter |= ui
                    .checkbox(&mut self.changed_only, tr("text.changed_only"))
                    .changed();
                if ui
                    .button(tr("text.revert"))
                    .on_hover_text(tr("text.revert_hint"))
                    .clicked()
                {
                    *table = original.clone();
                    replaced = true;
                }
            }
        });
        if replaced {
            self.refilter();
        }
        let Ok(table) = &mut self.table else {
            return action;
        };
        egui::CollapsingHeader::new(tr("text.add_string"))
            .id_salt("lh2-add")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("text.name"));
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut self.new_name)
                            .hint_text("doctor_hello")
                            .desired_width(180.0),
                    );
                    let valid = doctor_toolkit::text::valid_name(&self.new_name);
                    let hash = doctor_toolkit::hash::string_id(&self.new_name);
                    let taken = valid && table.find(hash).is_some();
                    ui.label(
                        RichText::new(match (valid, taken) {
                            (false, _) => tr("text.name_rule").to_owned(),
                            (true, true) => {
                                trf("text.name_taken", &[("hash", &format!("{hash:08x}"))])
                            }
                            (true, false) => trf(
                                "text.name_id",
                                &[("hash", &format!("{hash:08x}")), ("name", &self.new_name)],
                            ),
                        })
                        .small(),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(tr("text.text"));
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut self.new_text)
                            .desired_width(320.0),
                    );
                });
                if self.new_everywhere {
                    // Texts of single languages; the others get the text above.
                    let mut remove = None;
                    for (i, (code, text)) in self.new_translations.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add(
                                doctor_toolkit_mods::theme::line_edit(code)
                                    .hint_text(tr("text.language_code"))
                                    .desired_width(50.0),
                            )
                            .on_hover_text(tr("text.language_code_hint"));
                            ui.add(
                                doctor_toolkit_mods::theme::line_edit(text).desired_width(320.0),
                            );
                            if ui.small_button("×").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        self.new_translations.remove(i);
                    }
                    if ui
                        .small_button(tr("text.add_translation"))
                        .on_hover_text(tr("text.language_code_hint"))
                        .clicked()
                    {
                        self.new_translations.push(Default::default());
                    }
                }
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.new_everywhere, tr("text.every_language"))
                        .on_hover_text(tr("text.every_language_hint"));
                    let ok = doctor_toolkit::text::valid_name(&self.new_name)
                        && table
                            .find(doctor_toolkit::hash::string_id(&self.new_name))
                            .is_none();
                    if ui
                        .add_enabled(ok, egui::Button::new(tr("text.add")))
                        .on_hover_text(tr("text.add_hint"))
                        .clicked()
                    {
                        action = Some(TextAction::AddString {
                            name: self.new_name.trim().to_owned(),
                            text: self.new_text.clone(),
                            everywhere: self.new_everywhere,
                            translations: self
                                .new_translations
                                .iter()
                                .filter(|(code, _)| !code.trim().is_empty())
                                .map(|(code, text)| (code.trim().to_owned(), text.clone()))
                                .collect(),
                        });
                    }
                });
            });
        let column = self.language;
        let rows = &self.rows;
        let original_rows: Vec<Option<String>> = match &self.game_original {
            Some(original) => rows
                .iter()
                .map(|&entry| {
                    let row = original.find(table.hashes[entry])?;
                    let text = original.strings.get(column)?.get(row)?;
                    (*text != table.strings[column][entry]).then(|| text.clone())
                })
                .collect(),
            None => Vec::new(),
        };
        // In a tab the table takes the rest of it (stage 56); in a
        // scrolling panel it keeps its height.
        let height = match ui.available_height() {
            h if h.is_finite() && h > 420.0 && h < 10_000.0 => h - 4.0,
            _ => 420.0,
        };
        let mut builder = TableBuilder::new(ui);
        if std::mem::take(&mut self.reading.restore_scroll) {
            builder = builder.vertical_scroll_offset(self.reading.offset[1]);
        }
        let output = builder
            .id_salt("lh2-table")
            .striped(true)
            .column(Column::exact(80.0))
            .column(Column::remainder())
            .max_scroll_height(height)
            .body(|body| {
                body.rows(ROW_HEIGHT, rows.len(), |mut row| {
                    let entry = rows[row.index()];
                    let original = original_rows.get(row.index()).cloned().flatten();
                    row.col(|ui| {
                        let hash =
                            RichText::new(format!("{:08x}", table.hashes[entry])).monospace();
                        match &original {
                            Some(text) => {
                                ui.label(hash.color(crate::app::theme::edited(ui)))
                                    .on_hover_text(trf("text.original", &[("text", text)]));
                            }
                            None => {
                                ui.label(hash.weak());
                            }
                        }
                    });
                    row.col(|ui| {
                        let mut edit = doctor_toolkit_mods::theme::line_edit(
                            &mut table.strings[column][entry],
                        )
                        .desired_width(f32::INFINITY);
                        if original.is_some() {
                            edit = edit.text_color(CHANGED);
                        }
                        let response = self.reading.edit(ui, edit, Some(table.hashes[entry]));
                        if let Some(text) = &original {
                            response.on_hover_text(trf("text.original", &[("text", text)]));
                        }
                    });
                });
            });
        self.reading.offset = output.state.clamped_offset().into();
        if refilter {
            self.refilter();
        }
        if self.save_everywhere && matches!(action, Some(TextAction::Save(_))) {
            action = Some(TextAction::SaveEverywhere(self.everywhere_edits()));
        }
        action
    }
}

// ------------------------------------------------------------ view registry

/// Localised string tables (`lh2`).
pub const VIEW: crate::views::ViewEntry = crate::views::ViewEntry {
    id: "text",
    load: load_view,
};

fn load_view(
    source: &mut crate::views::ViewSource<'_>,
) -> Option<Box<dyn crate::views::ResourceViewer>> {
    if source.type_id != LH2 {
        return None;
    }
    let view = match source.edited(source.index) {
        Some(data) => {
            let table = data.and_then(|d| StringTable::parse(&d).map_err(|e| e.to_string()));
            let original = source
                .original(source.index)
                .and_then(|d| StringTable::parse(&d).ok());
            TextView::from_table(table, original)
        }
        None => TextView::load(source.stream, source.index)?,
    };
    Some(Box::new(view))
}

impl crate::views::ResourceViewer for TextView {
    /// The editor fills its tab (stage 56).
    fn tab_body(&self) -> crate::views::TabBody {
        crate::views::TabBody::Fill
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        _cx: &mut crate::views::ViewContext<'_>,
    ) -> Option<ViewAction> {
        match TextView::show(self, ui)? {
            TextAction::Save(table) => Some(ViewAction::SaveStrings(table)),
            TextAction::AddString {
                name,
                text,
                everywhere,
                translations,
            } => Some(ViewAction::AddString {
                name,
                text,
                everywhere,
                translations,
            }),
            TextAction::SaveEverywhere(edits) => Some(crate::views::ViewAction::EditStrings(edits)),
        }
    }

    fn has_unsaved_edits(&self) -> bool {
        TextView::has_unsaved_edits(self)
    }

    fn reading(&self) -> Option<crate::reading::Reading> {
        let mut place = self.reading.clone();
        place.filter.clone_from(&self.filter);
        place.column = self.language;
        place.changed_only = self.changed_only;
        Some(place)
    }

    fn resume_reading(&mut self, mut place: crate::reading::Reading) {
        let Ok(table) = &self.table else { return };
        if place.column >= table.strings.len() {
            return;
        }
        self.language = place.column;
        self.filter = std::mem::take(&mut place.filter);
        self.changed_only = place.changed_only && self.game_original.is_some();
        self.reading = place.resume();
        self.refilter();
    }

    fn recovery_edit(&self) -> Option<RecoveryEdit> {
        let (table, saved) = (self.table.as_ref().ok()?, self.saved.as_ref()?);
        // Only changed rows, including every language, never the entire game table.
        let rows: Vec<_> = table
            .hashes
            .iter()
            .enumerate()
            .filter_map(|(i, &hash)| {
                let at = saved.find(hash);
                table
                    .strings
                    .iter()
                    .zip(&saved.strings)
                    .any(|(new, old)| at.and_then(|j| old.get(j)) != new.get(i))
                    .then(|| (hash, row(table, hash).unwrap_or_default()))
            })
            .collect();
        (!rows.is_empty()).then_some(RecoveryEdit::Strings(rows))
    }

    fn recovery_compare(&self, edit: &RecoveryEdit) -> Option<(String, bool)> {
        let RecoveryEdit::Strings(rows) = edit else {
            return None;
        };
        let saved = self.saved.as_ref()?;
        let mut valid = !rows.is_empty() && rows.windows(2).all(|pair| pair[0].0 < pair[1].0);
        let current = rows
            .iter()
            .map(|(hash, texts)| {
                let recorded = row(saved, *hash);
                valid &= recorded.is_some() && texts.len() == saved.strings.len();
                (*hash, recorded.unwrap_or_else(|| vec!["—".into()]))
            })
            .collect();
        Some((RecoveryEdit::Strings(current).preview(), valid))
    }

    fn recover(&mut self, edit: &RecoveryEdit) -> bool {
        let (RecoveryEdit::Strings(rows), Ok(table)) = (edit, &mut self.table) else {
            return false;
        };
        for (hash, texts) in rows {
            set_row(table, *hash, Some(texts.clone()));
        }
        // Recovery never broadens the scope of a later save.
        self.save_everywhere = false;
        self.refilter();
        true
    }

    fn draft(&self) -> Option<Box<dyn Any>> {
        if !TextView::has_unsaved_edits(self) {
            return None;
        }
        Some(Box::new(Draft {
            base: self.saved.clone()?,
            mine: self.table.as_ref().ok()?.clone(),
        }))
    }

    fn restore_draft(&mut self, draft: Box<dyn Any>) -> Carried {
        match draft.downcast::<Draft>() {
            Ok(draft) => self.merge(*draft),
            Err(_) => Carried::default(),
        }
    }

    fn transfer_draft(&mut self, to: &mut dyn crate::views::ResourceViewer) -> bool {
        let Some(other) = (to as &mut dyn Any).downcast_mut::<Self>() else {
            return false;
        };
        // The text and its save scope travel together. The language, search
        // and Add string form stay with the tab or inspector where set.
        std::mem::swap(&mut self.table, &mut other.table);
        std::mem::swap(&mut self.saved, &mut other.saved);
        std::mem::swap(&mut self.game_original, &mut other.game_original);
        std::mem::swap(&mut self.save_everywhere, &mut other.save_everywhere);
        for view in [self, other] {
            if let Ok(table) = &view.table {
                view.language = view.language.min(table.strings.len().saturating_sub(1));
                if view.changed_only
                    || !view.filter.is_empty()
                    || view.rows.len() != table.hashes.len()
                {
                    view.refilter();
                }
            }
        }
        true
    }

    fn save_draft(&mut self) -> Result<Vec<ViewAction>, String> {
        let table = self.table.as_ref().map_err(Clone::clone)?;
        if self.save_everywhere {
            return Ok(vec![ViewAction::EditStrings(self.everywhere_edits())]);
        }
        Ok(vec![ViewAction::SaveStrings(table.clone())])
    }

    fn depends_on_others(&self) -> bool {
        false
    }

    fn state(&self) -> Option<Box<dyn Any>> {
        Some(Box::new(Kept {
            filter: self.filter.clone(),
            language: self.language,
            changed_only: self.changed_only,
            save_everywhere: self.save_everywhere,
            new_name: self.new_name.clone(),
            new_text: self.new_text.clone(),
            new_everywhere: self.new_everywhere,
            new_translations: self.new_translations.clone(),
        }))
    }

    fn restore(&mut self, state: Box<dyn Any>) {
        let (Ok(kept), Ok(table)) = (state.downcast::<Kept>(), &self.table) else {
            return;
        };
        let kept = *kept;
        self.language = kept.language.min(table.strings.len().saturating_sub(1));
        self.filter = kept.filter;
        self.changed_only = kept.changed_only && self.game_original.is_some();
        self.save_everywhere = kept.save_everywhere;
        self.new_everywhere = kept.new_everywhere;
        // The string of the form is in the table now: the form is done.
        let added = doctor_toolkit::text::valid_name(&kept.new_name)
            && table
                .find(doctor_toolkit::hash::string_id(&kept.new_name))
                .is_some();
        if !added {
            self.new_name = kept.new_name;
            self.new_text = kept.new_text;
            self.new_translations = kept.new_translations;
        }
        self.refilter();
    }
}

#[cfg(test)]
mod draft_tests {
    use super::*;
    use crate::views::ResourceViewer as _;

    fn table(rows: &[(u32, &str)]) -> StringTable {
        StringTable {
            version: 0,
            flags: 0,
            languages: vec!["en".into()],
            hashes: rows.iter().map(|r| r.0).collect(),
            strings: vec![rows.iter().map(|r| r.1.to_owned()).collect()],
        }
    }

    fn carry(from: &TextView, to: StringTable) -> (TextView, Carried) {
        let mut new = TextView::from_table(Ok(to), None);
        let carried = new.restore_draft(from.draft().expect("a draft"));
        (new, carried)
    }

    #[test]
    fn two_languages_keep_their_own_views_of_one_draft() {
        let mut data = table(&[(1, "one"), (2, "two")]);
        data.languages.push("fr".into());
        data.strings.push(vec!["un".into(), "deux".into()]);
        let mut english = TextView::from_table(Ok(data.clone()), None);
        let mut french = TextView::from_table(Ok(data), None);
        french.language = 1;
        french.filter = "un".into();
        french.new_name = "another_line".into();
        assert!(english.set_text(1, "Hello"));
        assert!(english.transfer_draft(&mut french));
        assert_eq!(french.language, 1);
        assert_eq!(french.rows, [0]);
        assert_eq!(french.text(1), Some("un"));
        assert!(french.set_text(1, "Bonjour"));
        assert!(french.transfer_draft(&mut english));
        assert_eq!(french.new_name, "another_line");
        assert_eq!(english.language, 0);
        assert_eq!(english.text(1), Some("Hello"));
        assert!(english.filter.is_empty());
        let edits = english.save_draft().unwrap();
        let [ViewAction::SaveStrings(saved)] = edits.as_slice() else {
            panic!("one table")
        };
        assert_eq!(saved.strings[0][0], "Hello");
        assert_eq!(saved.strings[1][0], "Bonjour");
    }

    #[test]
    fn a_draft_moves_to_the_new_version_entry_by_entry() {
        let mut view = TextView::from_table(Ok(table(&[(1, "one"), (3, "three")])), None);
        assert!(view.draft().is_none());
        assert!(view.set_text(3, "typed"));
        // Another entry changed and one was added before it: the edit fits.
        let (new, carried) = carry(&view, table(&[(1, "ONE"), (2, "two"), (3, "three")]));
        assert!(carried.is_whole());
        assert_eq!((new.text(1), new.text(3)), (Some("ONE"), Some("typed")));
        assert!(new.has_unsaved_edits());
        // The edit was just recorded: nothing is left to save.
        let (new, carried) = carry(&view, table(&[(1, "one"), (3, "typed")]));
        assert!(carried.is_whole() && !new.has_unsaved_edits());
        // The same entry changed elsewhere: the typed text stays, named.
        let (new, carried) = carry(&view, table(&[(1, "one"), (3, "other")]));
        assert_eq!(carried.conflicts, ["00000003: other"]);
        assert_eq!(new.text(3), Some("typed"));
        // The entry is gone: the text is in the message.
        let (_, carried) = carry(&view, table(&[(1, "one")]));
        assert_eq!(carried.lost, ["00000003: typed"]);
    }

    /// GUI-14: "Revert to original" of a table with an added string: the
    /// rows shown are of the table that is there now.
    #[test]
    fn revert_after_a_string_was_added() {
        let original = table(&[(1, "Hello"), (2, "World")]);
        let edited = table(&[(1, "Hello"), (2, "World"), (3, "New")]);
        let mut view = TextView::from_table(Ok(edited), Some(original));
        let ctx = egui::Context::default();
        let mut draw = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| {
                let _ = TextView::show(&mut view, ui);
            });
            frame.textures_delta.clear();
            frame
        };
        let _ = draw(vec![]);
        let button = tr("text.revert");
        let pos = (draw(vec![]).shapes.iter())
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == button => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("the button");
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = draw(vec![egui::Event::PointerMoved(pos), click(true)]);
        let _ = draw(vec![click(false)]);
        assert_eq!(view.table.unwrap().hashes.len(), 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_everywhere_keeps_the_text_of_each_language() {
        let mut table = doctor_toolkit::testing::sample_table(["one", "two"]);
        let hash = table.hashes[0];
        table.strings = vec![table.strings[0].clone(); 3];
        table.languages = vec!["enUS".into(), "frFR".into(), "deDE".into()];
        let mut view = TextView::from_table(Ok(table), None);
        view.set_text(hash, "Hello");
        let edit = |text: &str, language: Option<&str>| StringEdit {
            hash,
            text: text.into(),
            language: language.map(str::to_owned),
        };
        assert_eq!(view.everywhere_edits(), [edit("Hello", None)]);
        view.language = 1;
        view.set_text(hash, "Bonjour");
        let edits = [edit("Hello", Some("enUS")), edit("Bonjour", Some("frFR"))];
        assert_eq!(view.everywhere_edits(), edits);
    }

    #[test]
    fn recovery_keeps_changed_rows_and_languages_only() {
        use crate::views::ResourceViewer;
        let mut table = doctor_toolkit::testing::sample_table(["one", "two"]);
        let hash = table.hashes[0];
        table.strings = vec![table.strings[0].clone(); 2];
        table.languages = vec!["enUS".into(), "frFR".into()];
        let mut view = TextView::from_table(Ok(table.clone()), None);
        view.language = 1;
        view.set_text(hash, "Bonjour");
        let edit = view.recovery_edit().unwrap();
        assert_eq!(
            edit,
            RecoveryEdit::Strings(vec![(hash, vec!["one".into(), "Bonjour".into()])])
        );
        let mut fresh = TextView::from_table(Ok(table), None);
        assert!(fresh.recovery_compare(&edit).unwrap().1);
        assert!(
            !fresh
                .recovery_compare(&RecoveryEdit::Strings(vec![(hash, vec![])]))
                .unwrap()
                .1
        );
        assert!(fresh.recover(&edit));
        assert_eq!(fresh.recovery_edit().unwrap(), edit);
        assert!(!fresh.save_everywhere);
    }
}
