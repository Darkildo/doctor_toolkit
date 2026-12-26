//! Keep the first visible item at the same pixel offset when a later
//! snapshot inserts rows above it. Neither the old row number nor a saved
//! absolute offset alone identifies the same item in the new list.
use super::*;

impl Row {
    fn same_item(&self, before: &Known, other: &Self, after: &Known) -> bool {
        match (self, other) {
            (Self::Folder { at: a, .. }, Self::Folder { at: b, .. }) => {
                before.entry(*a).dir == after.entry(*b).dir
            }
            (Self::Type { at: a, .. }, Self::Type { at: b, .. }) => {
                let (a, b) = (before.entry(*a), after.entry(*b));
                a.dir == b.dir && a.type_tag == b.type_tag
            }
            (Self::Entry(a), Self::Entry(b)) => before.entry(*a).id == after.entry(*b).id,
            (Self::Unknown(a), Self::Unknown(b)) => {
                before.status.unknown_files[*a] == after.status.unknown_files[*b]
            }
            _ => false,
        }
    }
}

impl Rows {
    pub(super) fn restore_offset(&self, known: &Known, items: &[Row], stride: f32) -> Option<f32> {
        let (before, _, _) = self.of.as_ref()?;
        let i = (self.offset / stride).floor() as usize;
        let old = self.rows.get(i)?;
        let at = items
            .iter()
            .position(|row| old.same_item(before, row, known))?;
        Some(at as f32 * stride + self.offset % stride)
    }
}
