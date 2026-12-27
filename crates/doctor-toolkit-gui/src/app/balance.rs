//! The Balance tab: the tables of `doctor_toolkit::balance` — weapons,
//! people, families, venues, prices, vehicles — with a filter, sorting, the
//! number of the game beside the changed one, changes of one cell or of many
//! at once, comparison with another mod, and CSV files both ways. What the
//! numbers are and how they are written is the library's; the tab shows it.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::Path;

use doctor_toolkit::balance::{
    self, Cell, Change, Column, Confidence, Edit, Other, Plan, RowView, Sheet, TableView, csv,
};
use doctor_toolkit::mods::ModManager;
use doctor_toolkit_mods::i18n::{language, tr, trf, trn};
use egui::{Color32, RichText};
use egui_extras::{Column as TableColumn, TableBuilder};

use super::dock::{DockOp, Pane};
use super::{BrowserApp, Level};
use crate::nav::Location;

const CHANGED: Color32 = crate::changes_view::PENDING;
const OTHER: Color32 = Color32::from_rgb(0x60, 0xa8, 0xe0);
const ERROR: Color32 = Color32::from_rgb(230, 90, 80);
const ROW: f32 = 22.0;
/// Lines of the preview; the rest is counted.
const LINES: usize = 400;

/// What the rows are ordered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    Name,
    Column(usize),
}

/// What a mass change does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Mode {
    #[default]
    Multiply,
    Add,
    Set,
}

impl Mode {
    const ALL: [(Self, &'static str); 3] = [
        (Self::Multiply, "balance.multiply"),
        (Self::Add, "balance.add"),
        (Self::Set, "balance.set"),
    ];
}

/// What a change will do, shown before it is recorded.
pub(crate) struct Preview {
    pub edits: Vec<Edit>,
    pub plan: Plan,
    /// Rows and columns of a file the table does not have.
    pub skipped: Vec<String>,
    title: String,
}

/// The game and the state of the workspace a table was read from.
type Seen = (usize, (usize, u64), String, &'static str);

/// The Balance tab.
#[derive(Default)]
pub(crate) struct Balance {
    /// Id of the table shown; empty before the tab was opened.
    pub table: String,
    pub filter: String,
    pub group: Option<String>,
    pub changed_only: bool,
    pub different_only: bool,
    pub order: Option<(Order, bool)>,
    /// Ids of the rows a mass change is for; every shown row when empty.
    pub picked: BTreeSet<String>,
    /// Ids of the columns a mass change is for.
    pub columns: BTreeSet<String>,
    pub mode: Mode,
    pub amount: String,
    pub preview: Option<Preview>,
    /// The cell being typed into: row, column, text, and whether it still
    /// waits for the keyboard.
    editing: Option<(String, usize, String, bool)>,
    sheet: Option<Sheet>,
    pub view: Option<TableView>,
    pub error: Option<String>,
    seen: Option<Seen>,
    scroll: f32,
}

impl Balance {
    /// Reads the table again when the game, the workspace, the table or the
    /// language is another.
    pub fn refresh(&mut self, app: &BrowserApp) {
        if self.table.is_empty() {
            self.table = balance::tables()[0].id.clone();
        }
        let game = app
            .game
            .as_ref()
            .map_or(0, |g| std::sync::Arc::as_ptr(g) as usize);
        let seen = (game, app.history_place(), self.table.clone(), language());
        if self.seen.as_ref() == Some(&seen) {
            return;
        }
        let same_data = self
            .seen
            .as_ref()
            .is_some_and(|s| s.0 == seen.0 && s.1 == seen.1);
        if self.seen.as_ref().is_some_and(|s| s.2 != seen.2) {
            self.order = None;
            self.group = None;
            self.picked.clear();
            self.columns.clear();
            self.editing = None;
            self.scroll = 0.0;
        }
        self.seen = Some(seen);
        let read = || -> Result<Sheet, String> {
            let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
            Sheet::open(game, app.workspace.as_ref()).map_err(|e| e.to_string())
        };
        self.error = None;
        if !same_data || self.sheet.is_none() {
            let other = self.sheet.as_mut().and_then(|s| s.compare_with(None));
            self.sheet = match read() {
                Ok(mut sheet) => {
                    sheet.compare_with(other);
                    Some(sheet)
                }
                Err(error) => {
                    self.error = Some(error);
                    None
                }
            };
            // It was worked out for the numbers before.
            self.preview = None;
        }
        self.read_view();
    }

    fn read_view(&mut self) {
        let Some(sheet) = &self.sheet else {
            self.view = None;
            return;
        };
        match sheet.table(&self.table, language()) {
            Ok(view) => self.view = Some(view),
            Err(error) => {
                self.view = None;
                self.error = Some(error.to_string());
            }
        }
    }

    /// Numbers of the rows the filters leave, in the chosen order.
    pub fn shown(&self) -> Vec<usize> {
        let Some(view) = &self.view else {
            return Vec::new();
        };
        let words: Vec<String> = self
            .filter
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let mut rows: Vec<usize> = (0..view.rows.len())
            .filter(|&i| {
                let row = &view.rows[i];
                (self.group.is_none() || row.group == self.group)
                    && (!self.changed_only || row.changed())
                    && (!self.different_only
                        || row
                            .cells
                            .iter()
                            .any(|c| c.number().is_some_and(|n| n.differs())))
                    && (words.is_empty() || {
                        let mut text = format!("{} {}", row.name, row.id);
                        for cell in &row.cells {
                            if let Cell::Text(t) = cell {
                                text.push(' ');
                                text.push_str(t);
                            }
                        }
                        let text = text.to_lowercase();
                        words.iter().all(|w| text.contains(w))
                    })
            })
            .collect();
        if let Some((order, down)) = self.order {
            rows.sort_by(|&a, &b| {
                let (a, b) = (&view.rows[a], &view.rows[b]);
                let (ordering, empty) = match order {
                    Order::Name => (a.name.to_lowercase().cmp(&b.name.to_lowercase()), None),
                    Order::Column(c) => compare(a.cell(c), b.cell(c)),
                };
                // Empty cells stay at the end whichever way it goes.
                match empty {
                    Some(ordering) => ordering,
                    None if down => ordering.reverse(),
                    None => ordering,
                }
            });
        }
        rows
    }

    /// The cells a mass change is for: the picked rows (or every shown one)
    /// and the picked columns.
    pub fn cells(&self) -> Vec<(String, String)> {
        let Some(view) = &self.view else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for i in self.shown() {
            let row = &view.rows[i];
            if !self.picked.is_empty() && !self.picked.contains(&row.id) {
                continue;
            }
            for (column, cell) in view.table.columns.iter().zip(&row.cells) {
                if self.columns.contains(&column.id) && column.editable() && cell.number().is_some()
                {
                    out.push((row.id.clone(), column.id.clone()));
                }
            }
        }
        out
    }

    /// The edits of the mass change as it is entered.
    pub fn bulk(&self) -> Result<Vec<Edit>, String> {
        let amount = csv::parse_number(&self.amount, ';')?;
        let change = match self.mode {
            Mode::Multiply => Change::Multiply(amount),
            Mode::Add => Change::Add(amount),
            Mode::Set => Change::Set(amount),
        };
        Ok(self
            .cells()
            .into_iter()
            .map(|(row, column)| self.edit(row, column, change))
            .collect())
    }

    fn edit(&self, row: String, column: String, change: Change) -> Edit {
        Edit {
            table: self.table.clone(),
            row,
            column,
            change,
        }
    }

    /// Works out what `edits` do and shows it before anything is recorded.
    pub fn show_preview(
        &mut self,
        edits: Vec<Edit>,
        skipped: Vec<String>,
        title: String,
    ) -> Result<(), String> {
        let sheet = self.sheet.as_ref().ok_or(tr("edits.no_game"))?;
        let plan = balance::plan(sheet, &edits).map_err(|e| e.to_string())?;
        self.preview = Some(Preview {
            edits,
            plan,
            skipped,
            title,
        });
        Ok(())
    }

    /// Reads a CSV file and shows what it changes; the table becomes that of
    /// the file.
    pub fn import(&mut self, path: &Path) -> Result<(), String> {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let sheet = self.sheet.as_ref().ok_or(tr("edits.no_game"))?;
        let import = csv::read(sheet, &data).map_err(|e| e.to_string())?;
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.show_preview(import.edits, import.skipped, title)?;
        self.table = import.table;
        Ok(())
    }

    /// The shown table as a CSV file.
    pub fn export(&self, style: csv::Style, originals: bool) -> Option<Vec<u8>> {
        let view = self.view.as_ref()?;
        Some(csv::write(
            view,
            &csv::Options {
                style,
                lang: language(),
                originals,
                changed_only: self.changed_only,
            },
        ))
    }

    /// Compares with a mod, a project or a workspace, or with nothing.
    pub fn compare(&mut self, app: &BrowserApp, what: Option<&str>) -> Result<(), String> {
        let other = what
            .map(|what| {
                let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
                Other::open(game, app.workspace.as_ref(), what).map_err(|e| e.to_string())
            })
            .transpose()?;
        if other.is_none() {
            self.different_only = false;
        }
        if let Some(sheet) = &mut self.sheet {
            sheet.compare_with(other);
        }
        self.read_view();
        Ok(())
    }

    fn compared(&self) -> Option<&str> {
        Some(&self.sheet.as_ref()?.compared_with()?.title)
    }
}

/// The order of two cells, and that of an empty cell and one that is not.
fn compare(a: &Cell, b: &Cell) -> (Ordering, Option<Ordering>) {
    match (a, b) {
        (Cell::Number(a), Cell::Number(b)) => {
            let (a, b) = (a.now(), b.now());
            let order = a.min.total_cmp(&b.min).then(a.max.total_cmp(&b.max));
            (order, None)
        }
        (Cell::Text(a), Cell::Text(b)) => (a.to_lowercase().cmp(&b.to_lowercase()), None),
        (Cell::Empty, Cell::Empty) => (Ordering::Equal, None),
        (Cell::Empty, _) => (Ordering::Greater, Some(Ordering::Greater)),
        (_, Cell::Empty) => (Ordering::Less, Some(Ordering::Less)),
        _ => (Ordering::Equal, None),
    }
}

fn confidence_text(confidence: Confidence) -> &'static str {
    match confidence {
        Confidence::Game => tr("balance.known_game"),
        Confidence::Code => tr("balance.known_code"),
        Confidence::Data => tr("balance.known_data"),
        Confidence::Guess => tr("balance.known_guess"),
    }
}

/// What a cell or a heading asks for.
enum Ask {
    Edit(usize, usize),
    Record(Vec<Edit>),
    Revert(Vec<(String, String)>),
    GoTo(usize),
    Order(Order),
}

fn column_hint(ui: &mut egui::Ui, column: &Column) {
    let lang = language();
    ui.strong(column.heading(lang));
    if !column.about.get(lang).is_empty() {
        ui.label(column.about.get(lang));
    }
    if column.editable() {
        ui.label(trf("balance.bounds", &[("bounds", &column.bounds())]));
    }
    let known = confidence_text(column.confidence);
    if column.confidence.is_confirmed() {
        ui.label(RichText::new(known).weak());
    } else {
        ui.colored_label(CHANGED, known);
    }
}

fn cell_hint(ui: &mut egui::Ui, row: &RowView, column: &Column, cell: &Cell, other: Option<&str>) {
    ui.strong(format!("{}: {}", row.name, column.title.get(language())));
    let Some(n) = cell.number() else { return };
    ui.label(trf("balance.now", &[("value", &n.now().text(column))]));
    match n.original() {
        Some(original) => {
            let mut text = trf("balance.original", &[("value", &original.text(column))]);
            if let Some(percent) = n.percent().filter(|_| n.changed()) {
                text += &format!(" ({percent:+.0}%)");
            }
            ui.label(text);
        }
        None => {
            ui.label(tr("balance.no_original"));
        }
    }
    if let (Some(name), Some(value)) = (other, n.other()) {
        ui.colored_label(OTHER, format!("{name}: {}", value.text(column)));
    }
    if n.values.len() > 1 {
        ui.label(trn("balance.things", n.values.len() as u64, &[]));
    }
    let apart = n.apart();
    if !apart.is_empty() {
        let values: Vec<String> = apart.iter().map(|v| column.format(*v)).collect();
        ui.colored_label(
            CHANGED,
            trf("balance.apart", &[("values", &values.join(", "))]),
        );
    }
    if column.editable() {
        ui.label(trf("balance.bounds", &[("bounds", &column.bounds())]));
    }
    if !n.confidence.is_confirmed() {
        ui.colored_label(CHANGED, confidence_text(n.confidence));
    }
    if column.kept_by_saves() {
        ui.colored_label(CHANGED, tr("balance.kept_by_saves"));
    }
}

fn names(rows: &[String]) -> String {
    let mut text = rows.iter().take(20).cloned().collect::<Vec<_>>().join(", ");
    if rows.len() > 20 {
        text += "…";
    }
    text
}

impl BrowserApp {
    /// Shows the Balance tab.
    pub(crate) fn open_balance(&mut self) {
        self.dock_ops.push(DockOp::Open(Pane::Balance));
    }

    /// Shows a table with the rows and columns of a preset: `weapons`,
    /// `weapons:pistol`.
    pub(crate) fn balance_preset(&mut self, value: &str) {
        let (table, filter) = value.split_once(':').unwrap_or((value, ""));
        if !table.is_empty() {
            if let Err(error) = balance::table(table) {
                self.preset_failed(&format!("DOCTOR_TOOLKIT_GUI_SHELL: balance: {error}"));
                return;
            }
            self.balance.table = table.to_owned();
        }
        self.balance.filter = filter.replace('+', " ");
        self.open_balance();
    }

    /// Opens the SimGroup at `loc` in its tab with object number `object`
    /// selected.
    pub(super) fn show_group_object(&mut self, loc: Location, object: usize) {
        let id = self.open_resource_tab(loc);
        let Some(doc) = self.docs.get_mut(&id) else {
            return;
        };
        for (_, view) in &mut doc.views {
            // Only the viewer of a SimGroup knows this state.
            view.restore(Box::new(crate::logic_view::ViewState::at(object)));
        }
    }

    /// Records `edits` as one operation.
    pub(crate) fn record_balance(&mut self, edits: &[Edit]) -> bool {
        let result = (|| {
            let game = self.game.clone().ok_or(tr("edits.no_game"))?;
            let ws = self.workspace_mut()?;
            balance::apply(&game, ws, edits).map_err(|e| e.to_string())
        })();
        let done = match result {
            Ok((plan, Some(label))) => {
                self.status = trf("balance.recorded", &[("label", &label)]);
                if let Some(note) = plan.notes.first() {
                    self.notify(Level::Info, note.clone());
                }
                true
            }
            Ok((_, None)) => {
                self.status = tr("balance.nothing").to_owned();
                true
            }
            Err(error) => {
                self.notify(
                    Level::Error,
                    trf("balance.cannot_record", &[("error", &error)]),
                );
                false
            }
        };
        self.after_edit(None);
        done
    }

    /// The Balance tab.
    pub(super) fn balance_pane(&mut self, ui: &mut egui::Ui) {
        // The tab reads the app while it is drawn.
        let mut tab = std::mem::take(&mut self.balance);
        tab.refresh(self);
        let mut asks = Vec::new();
        self.balance_top(ui, &mut tab, &mut asks);
        ui.separator();
        self.balance_bulk(ui, &mut tab, &mut asks);
        ui.separator();
        match (&tab.error, &tab.view) {
            (Some(error), _) => {
                ui.colored_label(ERROR, error);
            }
            (None, None) => {
                ui.weak(tr("edits.no_game"));
            }
            (None, Some(_)) => table_ui(ui, &mut tab, &mut asks),
        }
        self.balance_preview(ui, &mut tab, &mut asks);
        let mut go = None;
        for ask in asks {
            match ask {
                Ask::Order(order) => {
                    tab.order = match tab.order {
                        Some((old, false)) if old == order => Some((order, true)),
                        Some((old, true)) if old == order => None,
                        _ => Some((order, false)),
                    };
                }
                Ask::Edit(row, column) => {
                    if let Some(view) = &tab.view {
                        let row = &view.rows[row];
                        let column_of = &view.table.columns[column];
                        let text = row.cell(column).number().map_or_else(String::new, |n| {
                            n.now()
                                .single()
                                .map_or_else(String::new, |v| column_of.format(v))
                        });
                        tab.editing = Some((row.id.clone(), column, text, true));
                    }
                }
                Ask::Record(edits) => {
                    if self.record_balance(&edits) {
                        tab.preview = None;
                    }
                }
                Ask::Revert(cells) => {
                    let edits = tab
                        .view
                        .as_ref()
                        .map(|v| balance::revert(v, &cells))
                        .unwrap_or_default();
                    if edits.is_empty() {
                        self.status = tr("balance.nothing").to_owned();
                    } else {
                        self.record_balance(&edits);
                    }
                }
                Ask::GoTo(object) => go = Some(object),
            }
        }
        if let Some(object) = go
            && let Some((stream, resource)) = tab.sheet.as_ref().and_then(Sheet::objects_at)
        {
            self.show_group_object(Location { stream, resource }, object);
        }
        self.balance = tab;
    }

    fn balance_top(&mut self, ui: &mut egui::Ui, tab: &mut Balance, _asks: &mut Vec<Ask>) {
        let lang = language();
        ui.horizontal_wrapped(|ui| {
            for table in balance::tables() {
                let chosen = tab.table == table.id;
                if ui
                    .selectable_label(chosen, table.title.get(lang))
                    .on_hover_text(table.about.get(lang))
                    .clicked()
                {
                    tab.table = table.id.clone();
                }
            }
        });
        ui.separator();
        if let Ok(table) = balance::table(&tab.table) {
            ui.add(egui::Label::new(RichText::new(table.about.get(lang)).weak()).wrap());
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut tab.filter)
                    .desired_width(180.0)
                    .hint_text(tr("balance.filter_hint")),
            );
            if let Ok(table) = balance::table(&tab.table)
                && table.groups.len() > 1
            {
                let title = |id: &str| {
                    table
                        .groups
                        .iter()
                        .find(|g| g.id == id)
                        .map_or("", |g| g.title.get(lang))
                };
                egui::ComboBox::from_id_salt("balance-group")
                    .selected_text(tab.group.as_deref().map_or(tr("balance.all_groups"), title))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut tab.group, None, tr("balance.all_groups"));
                        for g in &table.groups {
                            ui.selectable_value(
                                &mut tab.group,
                                Some(g.id.clone()),
                                g.title.get(lang),
                            );
                        }
                    });
            }
            ui.checkbox(&mut tab.changed_only, tr("balance.changed_only"));
            ui.separator();
            self.compare_menu(ui, tab);
            if tab.compared().is_some() {
                ui.checkbox(&mut tab.different_only, tr("balance.different_only"));
            }
            ui.separator();
            ui.menu_button(tr("balance.csv"), |ui| {
                let commas = [
                    ("balance.export_comma", csv::Style::RUSSIAN),
                    ("balance.export_point", csv::Style::ENGLISH),
                ];
                for (key, style) in commas {
                    for originals in [false, true] {
                        let mut text = tr(key).to_owned();
                        if originals {
                            text += tr("balance.with_originals");
                        }
                        if ui
                            .add_enabled(tab.view.is_some(), egui::Button::new(text))
                            .clicked()
                        {
                            self.save_balance_csv(tab, style, originals);
                        }
                    }
                }
                ui.separator();
                if ui
                    .button(tr("balance.import"))
                    .on_hover_text(tr("balance.import_hint"))
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv", "txt"])
                        .pick_file()
                    && let Err(error) = tab.import(&path)
                {
                    self.notify(
                        Level::Error,
                        trf("balance.cannot_import", &[("error", &error)]),
                    );
                }
            });
            if let Some(view) = &tab.view {
                let shown = tab.shown().len();
                ui.weak(trf(
                    "balance.rows",
                    &[("shown", &shown), ("total", &view.rows.len())],
                ));
            }
        });
    }

    fn save_balance_csv(&mut self, tab: &Balance, style: csv::Style, originals: bool) {
        let Some(data) = tab.export(style, originals) else {
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("CSV", &["csv"])
            .set_file_name(format!("{}.csv", tab.table))
            .save_file()
        else {
            return;
        };
        match std::fs::write(&path, data) {
            Ok(()) => self.status = trf("resource.saved", &[("path", &path.display())]),
            Err(error) => self.notify(
                Level::Error,
                trf(
                    "resource.cannot_save",
                    &[("path", &path.display()), ("error", &error)],
                ),
            ),
        }
    }

    fn compare_menu(&mut self, ui: &mut egui::Ui, tab: &mut Balance) {
        let title = match tab.compared() {
            Some(name) => trf("balance.compared", &[("name", &name)]),
            None => tr("balance.compare").to_owned(),
        };
        let mut what: Option<Option<String>> = None;
        ui.menu_button(title, |ui| {
            if ui.button(tr("balance.compare_mod")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("ZIP", &["zip"])
                    .pick_file()
            {
                what = Some(Some(path.to_string_lossy().into_owned()));
            }
            if ui.button(tr("balance.compare_folder")).clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                what = Some(Some(path.to_string_lossy().into_owned()));
            }
            if let Some(manager) = self.game.as_ref().and_then(|g| ModManager::open(g).ok())
                && !manager.mods().is_empty()
            {
                ui.separator();
                ui.weak(tr("balance.compare_installed"));
                for m in manager.mods() {
                    if ui.button(&m.manifest.name).clicked() {
                        what = Some(Some(m.manifest.id.clone()));
                    }
                }
            }
            if tab.compared().is_some() {
                ui.separator();
                if ui.button(tr("balance.compare_none")).clicked() {
                    what = Some(None);
                }
            }
        });
        if let Some(what) = what
            && let Err(error) = tab.compare(self, what.as_deref())
        {
            self.notify(
                Level::Error,
                trf("balance.cannot_compare", &[("error", &error)]),
            );
        }
    }

    /// The line of the mass change: which columns, what to do, of how many
    /// cells.
    fn balance_bulk(&mut self, ui: &mut egui::Ui, tab: &mut Balance, asks: &mut Vec<Ask>) {
        let lang = language();
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("balance.bulk"))
                .on_hover_text(tr("balance.bulk_hint"));
            let Ok(table) = balance::table(&tab.table) else {
                return;
            };
            let title = match tab.columns.len() {
                0 => tr("balance.choose_columns").to_owned(),
                1 => table
                    .columns
                    .iter()
                    .find(|c| tab.columns.contains(&c.id))
                    .map_or_else(String::new, |c| c.title.get(lang).to_owned()),
                n => trn("balance.columns_n", n as u64, &[]),
            };
            ui.menu_button(title, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| {
                        for c in table.columns.iter().filter(|c| c.editable()) {
                            let mut on = tab.columns.contains(&c.id);
                            if ui.checkbox(&mut on, c.title.get(lang)).changed() {
                                if on {
                                    tab.columns.insert(c.id.clone());
                                } else {
                                    tab.columns.remove(&c.id);
                                }
                            }
                        }
                    });
            });
            if tab.picked.is_empty() {
                ui.weak(tr("balance.rows_shown"));
            } else {
                ui.label(trn("balance.rows_picked", tab.picked.len() as u64, &[]));
                if ui.small_button(tr("balance.unpick")).clicked() {
                    tab.picked.clear();
                }
            }
            for (mode, key) in Mode::ALL {
                ui.selectable_value(&mut tab.mode, mode, tr(key));
            }
            let field = ui.add(
                egui::TextEdit::singleline(&mut tab.amount)
                    .desired_width(70.0)
                    .hint_text(match tab.mode {
                        Mode::Multiply => "1.5",
                        Mode::Add => "100",
                        Mode::Set => "0",
                    }),
            );
            let cells = tab.cells();
            let ready = !cells.is_empty() && !tab.amount.trim().is_empty();
            let text = trn("balance.change_n", cells.len() as u64, &[]);
            let mut act = ui.add_enabled(ready, egui::Button::new(text)).clicked();
            act |= ready && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let look = ui
                .add_enabled(ready, egui::Button::new(tr("balance.look")))
                .on_hover_text(tr("balance.look_hint"))
                .clicked();
            if act || look {
                let done = tab.bulk().and_then(|edits| {
                    if act {
                        asks.push(Ask::Record(edits));
                        Ok(())
                    } else {
                        tab.show_preview(edits, Vec::new(), tr("balance.bulk").to_owned())
                    }
                });
                if let Err(error) = done {
                    self.notify(
                        Level::Error,
                        trf("balance.cannot_record", &[("error", &error)]),
                    );
                }
            }
            let changed = tab.view.as_ref().is_some_and(|v| {
                cells
                    .iter()
                    .any(|(r, c)| v.cell(r, c).is_some_and(|(cell, _)| cell.changed()))
            });
            if ui
                .add_enabled(changed, egui::Button::new(tr("balance.revert")))
                .on_hover_text(tr("balance.revert_hint"))
                .clicked()
            {
                asks.push(Ask::Revert(cells));
            }
        });
    }

    /// What a file or a mass change will do, with the button that does it.
    fn balance_preview(&mut self, ui: &mut egui::Ui, tab: &mut Balance, asks: &mut Vec<Ask>) {
        let Some(preview) = &tab.preview else { return };
        let mut open = true;
        let mut close = false;
        egui::Window::new(trf("balance.preview", &[("what", &preview.title)]))
            .id(egui::Id::unique("balance-preview"))
            .open(&mut open)
            .default_width(620.0)
            .default_height(420.0)
            .show(ui.ctx(), |ui| {
                let lines = &preview.plan.lines;
                ui.label(trn("balance.cells_change", lines.len() as u64, &[]));
                if !preview.skipped.is_empty() {
                    ui.colored_label(
                        CHANGED,
                        trf("balance.skipped", &[("rows", &names(&preview.skipped))]),
                    );
                }
                for note in preview.plan.notes.iter().take(5) {
                    ui.colored_label(CHANGED, note);
                }
                ui.separator();
                let height = (ui.available_height() - 40.0).max(120.0);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        egui::Grid::new("balance-lines")
                            .num_columns(4)
                            .striped(true)
                            .show(ui, |ui| {
                                for l in lines.iter().take(LINES) {
                                    let own = tab.view.as_ref().filter(|v| v.table.id == l.table);
                                    let name = own
                                        .and_then(|v| v.row(&l.row))
                                        .map_or(l.name.as_str(), |r| r.name.as_str());
                                    let title = balance::table(&l.table)
                                        .ok()
                                        .and_then(|t| t.columns.iter().find(|c| c.id == l.column))
                                        .map_or(l.title.as_str(), |c| c.title.get(language()));
                                    ui.label(name);
                                    ui.label(title);
                                    ui.label(RichText::new(&l.old).weak());
                                    ui.colored_label(CHANGED, &l.new);
                                    ui.end_row();
                                }
                            });
                        if lines.len() > LINES {
                            ui.weak(trf(
                                "wizard.more_lines",
                                &[("count", &(lines.len() - LINES))],
                            ));
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!lines.is_empty(), egui::Button::new(tr("balance.record")))
                        .clicked()
                    {
                        asks.push(Ask::Record(preview.edits.clone()));
                    }
                    if ui.button(tr("balance.cancel")).clicked() {
                        close = true;
                    }
                });
            });
        if !open || close {
            tab.preview = None;
        }
    }
}

/// The table: the names stay in place, the columns scroll.
fn table_ui(ui: &mut egui::Ui, tab: &mut Balance, asks: &mut Vec<Ask>) {
    let rows = tab.shown();
    let Some(view) = tab.view.take() else { return };
    let head = ui.spacing().interact_size.y + 22.0;
    let mut scroll = tab.scroll;
    egui::Panel::left("balance-names")
        .resizable(true)
        .default_size(260.0)
        .show(ui, |ui| {
            scroll = names_ui(ui, tab, &view, &rows, head, scroll, asks);
        });
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::horizontal()
            .id_salt(("balance-columns", &tab.table))
            .auto_shrink(false)
            .show(ui, |ui| {
                scroll = cells_ui(ui, tab, &view, &rows, head, scroll, asks);
            });
    });
    tab.scroll = scroll;
    tab.view = Some(view);
}

fn order_mark(order: Option<(Order, bool)>, of: Order) -> &'static str {
    match order {
        Some((o, false)) if o == of => " \u{2B06}",
        Some((o, true)) if o == of => " \u{2B07}",
        _ => "",
    }
}

fn names_ui(
    ui: &mut egui::Ui,
    tab: &mut Balance,
    view: &TableView,
    rows: &[usize],
    head: f32,
    scroll: f32,
    asks: &mut Vec<Ask>,
) -> f32 {
    let out = TableBuilder::new(ui)
        .id_salt("balance-names")
        .striped(true)
        .auto_shrink(false)
        .vertical_scroll_offset(scroll)
        .column(TableColumn::exact(22.0))
        .column(TableColumn::remainder().clip(true))
        .header(head, |mut header| {
            header.col(|ui| {
                let mut all =
                    !rows.is_empty() && rows.iter().all(|&i| tab.picked.contains(&view.rows[i].id));
                if ui
                    .checkbox(&mut all, "")
                    .on_hover_text(tr("balance.pick_all"))
                    .changed()
                {
                    for &i in rows {
                        if all {
                            tab.picked.insert(view.rows[i].id.clone());
                        } else {
                            tab.picked.remove(&view.rows[i].id);
                        }
                    }
                }
            });
            header.col(|ui| {
                let text = format!(
                    "{}{}",
                    tr("balance.name"),
                    order_mark(tab.order, Order::Name)
                );
                if ui
                    .add(egui::Button::new(RichText::new(text).strong()).frame(false))
                    .clicked()
                {
                    asks.push(Ask::Order(Order::Name));
                }
            });
        })
        .body(|body| {
            body.rows(ROW, rows.len(), |mut line| {
                let row = &view.rows[rows[line.index()]];
                line.col(|ui| {
                    let mut on = tab.picked.contains(&row.id);
                    if ui.checkbox(&mut on, "").changed() {
                        if on {
                            tab.picked.insert(row.id.clone());
                        } else {
                            tab.picked.remove(&row.id);
                        }
                    }
                });
                line.col(|ui| {
                    let mut text = RichText::new(&row.name);
                    if row.changed() {
                        text = text.color(CHANGED);
                    }
                    let response = ui.add(
                        egui::Label::new(text)
                            .truncate()
                            .selectable(false)
                            .sense(egui::Sense::click()),
                    );
                    let response = response.on_hover_ui(|ui| {
                        ui.strong(&row.name);
                        ui.weak(&row.id);
                        let lang = language();
                        if let Some(group) = view
                            .table
                            .groups
                            .iter()
                            .find(|g| Some(&g.id) == row.group.as_ref())
                        {
                            ui.label(group.title.get(lang));
                        }
                        if row.count > 1 {
                            ui.label(trn("balance.things", row.count as u64, &[]));
                        }
                        if !row.about.is_empty() {
                            ui.label(&row.about);
                        }
                    });
                    if response.double_clicked()
                        && let Some(object) = row.object
                    {
                        asks.push(Ask::GoTo(object));
                    }
                    response.context_menu(|ui| row_menu(ui, view, row, asks));
                });
            });
        });
    out.state.clamped_offset().y
}

fn row_menu(ui: &mut egui::Ui, view: &TableView, row: &RowView, asks: &mut Vec<Ask>) {
    if ui
        .add_enabled(row.object.is_some(), egui::Button::new(tr("balance.go_to")))
        .clicked()
        && let Some(object) = row.object
    {
        asks.push(Ask::GoTo(object));
    }
    if ui
        .add_enabled(row.changed(), egui::Button::new(tr("balance.revert_row")))
        .clicked()
    {
        asks.push(Ask::Revert(
            view.table
                .columns
                .iter()
                .map(|c| (row.id.clone(), c.id.clone()))
                .collect(),
        ));
    }
}

fn cells_ui(
    ui: &mut egui::Ui,
    tab: &mut Balance,
    view: &TableView,
    rows: &[usize],
    head: f32,
    scroll: f32,
    asks: &mut Vec<Ask>,
) -> f32 {
    let lang = language();
    let other = tab.compared().map(str::to_owned);
    // A column none of the shown rows has a value in is left out.
    let columns: Vec<usize> = (0..view.table.columns.len())
        .filter(|&c| rows.is_empty() || rows.iter().any(|&r| *view.rows[r].cell(c) != Cell::Empty))
        .collect();
    let width = if other.is_some() { 150.0 } else { 116.0 };
    let mut table = TableBuilder::new(ui)
        .id_salt(("balance-cells", &tab.table))
        .striped(true)
        .auto_shrink(false)
        .vertical_scroll_offset(scroll);
    for &c in &columns {
        let wide = view.table.columns[c].editable();
        table = table.column(
            TableColumn::initial(if wide { width } else { 160.0 })
                .at_least(60.0)
                .resizable(true)
                .clip(true),
        );
    }
    if columns.is_empty() {
        return scroll;
    }
    let out = table
        .header(head, |mut header| {
            for &c in &columns {
                let column = &view.table.columns[c];
                header.col(|ui| {
                    let mut text = column.title.get(lang).to_owned();
                    if let Some(unit) = &column.unit {
                        text += &format!(", {}", unit.get(lang));
                    }
                    if !column.confidence.is_confirmed() {
                        text += " ?";
                    }
                    text += order_mark(tab.order, Order::Column(c));
                    let mut rich = RichText::new(text).strong().small();
                    if tab.columns.contains(&column.id) {
                        rich = rich.underline();
                    }
                    let response = ui
                        .add(egui::Button::new(rich).frame(false).wrap())
                        .on_hover_ui(|ui| column_hint(ui, column));
                    if response.clicked() {
                        asks.push(Ask::Order(Order::Column(c)));
                    }
                    response.context_menu(|ui| {
                        if !column.editable() {
                            return;
                        }
                        let mut on = tab.columns.contains(&column.id);
                        if ui.checkbox(&mut on, tr("balance.pick_column")).changed() {
                            if on {
                                tab.columns.insert(column.id.clone());
                            } else {
                                tab.columns.remove(&column.id);
                            }
                        }
                        if ui.button(tr("balance.revert_column")).clicked() {
                            asks.push(Ask::Revert(
                                rows.iter()
                                    .map(|&r| (view.rows[r].id.clone(), column.id.clone()))
                                    .collect(),
                            ));
                        }
                    });
                });
            }
        })
        .body(|body| {
            body.rows(ROW, rows.len(), |mut line| {
                let r = rows[line.index()];
                for &c in &columns {
                    line.col(|ui| cell_ui(ui, tab, view, (r, c), other.as_deref(), asks));
                }
            });
        });
    out.state.clamped_offset().y
}

fn cell_ui(
    ui: &mut egui::Ui,
    tab: &mut Balance,
    view: &TableView,
    (r, c): (usize, usize),
    other: Option<&str>,
    asks: &mut Vec<Ask>,
) {
    let row = &view.rows[r];
    let column = &view.table.columns[c];
    let cell = row.cell(c);
    let number = match cell {
        Cell::Empty => return,
        Cell::Text(text) => {
            ui.add(egui::Label::new(RichText::new(text).weak()).truncate())
                .on_hover_text(text);
            return;
        }
        Cell::Number(n) => n,
    };
    let one = |change| {
        vec![Edit {
            table: view.table.id.clone(),
            row: row.id.clone(),
            column: column.id.clone(),
            change,
        }]
    };
    if let Some((id, at, text, fresh)) = &mut tab.editing
        && *id == row.id
        && *at == c
    {
        let value = csv::parse_number(text, ';').and_then(|v| column.check(v).map(|()| v));
        let mut field = egui::TextEdit::singleline(text).desired_width(f32::INFINITY);
        if value.is_err() {
            field = field.text_color(ERROR);
        }
        let response = ui.add(field);
        if std::mem::take(fresh) {
            response.request_focus();
        }
        let left = response.lost_focus();
        if let Err(error) = &value {
            response.on_hover_text(error);
        }
        if left {
            // Escape, and leaving the field with what was there, change
            // nothing.
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            match value {
                Ok(v) if !escape && number.now().single() != Some(v) => {
                    asks.push(Ask::Record(one(Change::Set(v))));
                }
                _ => {}
            }
            tab.editing = None;
        }
        return;
    }
    let response = if column.kind == balance::Kind::Bool {
        let mut on = number.now().max != 0.0;
        let response = ui.checkbox(&mut on, "");
        if response.changed() {
            asks.push(Ask::Record(one(Change::Set(f64::from(u8::from(on))))));
        }
        response
    } else {
        let mut job = egui::text::LayoutJob::default();
        let font = egui::TextStyle::Body.resolve(ui.style());
        let small = egui::TextStyle::Small.resolve(ui.style());
        let visuals = ui.visuals();
        let color = match number.changed() {
            true => CHANGED,
            false => visuals.text_color(),
        };
        let weak = visuals.weak_text_color();
        let mut part = |text: &str, font: &egui::FontId, color| {
            job.append(text, 0.0, egui::TextFormat::simple(font.clone(), color));
        };
        part(&number.now().text(column), &font, color);
        if number.changed()
            && let Some(original) = number.original()
        {
            part(&format!("  {}", original.text(column)), &small, weak);
            if let Some(percent) = number.percent() {
                part(&format!(" {percent:+.0}%"), &small, weak);
            }
        }
        if number.differs()
            && let Some(theirs) = number.other()
        {
            part(&format!("  {}", theirs.text(column)), &small, OTHER);
        }
        let response = ui.add(
            egui::Label::new(job)
                .truncate()
                .selectable(false)
                .sense(egui::Sense::click()),
        );
        if response.clicked() && column.editable() {
            asks.push(Ask::Edit(r, c));
        }
        response
    };
    let response = response.on_hover_ui(|ui| cell_hint(ui, row, column, cell, other));
    response.context_menu(|ui| {
        if ui
            .add_enabled(
                number.changed(),
                egui::Button::new(tr("balance.revert_cell")),
            )
            .clicked()
        {
            asks.push(Ask::Revert(vec![(row.id.clone(), column.id.clone())]));
        }
        if let Some(theirs) = number.other().and_then(|s| s.single())
            && number.differs()
            && ui.button(tr("balance.take_other")).clicked()
        {
            asks.push(Ask::Record(one(Change::Set(theirs))));
        }
        ui.separator();
        row_menu(ui, view, row, asks);
    });
}
