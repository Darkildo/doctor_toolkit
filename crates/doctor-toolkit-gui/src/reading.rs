//! Only navigation state goes in a project session. In particular a code
//! editor's undo stack and the text it contains never leave egui here.
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reading {
    pub cursor: Option<usize>,
    pub offset: [f32; 2],
    pub row: Option<u32>,
    pub column: usize,
    pub filter: String,
    pub changed_only: bool,
    #[serde(skip)]
    pub restore_scroll: bool,
    #[serde(skip)]
    restore_cursor: bool,
}

impl Reading {
    pub fn resume(mut self) -> Self {
        self.restore_scroll = true;
        self.restore_cursor = self.cursor.is_some();
        self.offset = self.offset.map(|v| v.clamp(0.0, 100_000_000.0));
        self
    }

    pub fn scroll(&mut self, area: egui::ScrollArea) -> egui::ScrollArea {
        if std::mem::take(&mut self.restore_scroll) {
            area.scroll_offset(self.offset.into())
        } else {
            area
        }
    }

    pub fn edit(
        &mut self,
        ui: &mut egui::Ui,
        edit: egui::TextEdit<'_>,
        row: Option<u32>,
    ) -> egui::Response {
        let mut out = edit.show(ui);
        if out.response.has_focus() || out.response.lost_focus() {
            self.cursor = out.cursor_range.map(|c| c.primary.index.0);
            self.row = row;
            self.restore_cursor = false;
        } else if self.restore_cursor
            && self.row == row
            && let Some(index) = self.cursor
        {
            // Position the caret without stealing focus from another panel.
            self.restore_cursor = false;
            let index = index.min(out.galley.text().chars().count());
            out.state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(index),
                )));
            out.state.store(ui.ctx(), out.response.id);
        }
        out.response.response
    }
}
