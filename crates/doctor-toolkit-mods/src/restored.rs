//! "Restore originals" in words, for the editor and the mod manager: what
//! `doctor_toolkit::restore` did, what is not the original, and the question
//! about files another program changed.

use doctor_toolkit::restore::{Changed, LeftKind, Restored};

use crate::WARN;
use crate::i18n::{tr, trf, trn};

/// How many files or reasons a text names.
const SHOWN: usize = 12;

/// What was done and what is not the original, a line each.
pub fn text(done: &Restored) -> String {
    let files = done.files.restored.len() + done.files.removed.len();
    let mut lines = Vec::new();
    if files > 0 {
        lines.push(trn("restore.done", files as u64, &[]));
    }
    if !done.others.is_empty() {
        lines.push(trf("restore.others", &[("files", &done.others.join(", "))]));
    }
    if let Some(place) = &done.kept_in {
        let count = done.accepted.len() as u64;
        lines.push(trn("restore.accepted", count, &[("place", place)]));
    }
    if lines.is_empty() {
        lines.push(tr("restore.nothing").to_owned());
    }
    let mut problems: Vec<String> = Vec::new();
    for left in &done.left {
        let what: &dyn std::fmt::Display = &left.what;
        problems.push(match left.kind {
            LeftKind::Changed => trf("restore.left_changed", &[("file", what)]),
            LeftKind::OldToolkit => trf("restore.left_old", &[("file", what)]),
            LeftKind::Failed => trf("restore.left_failed", &[("error", what)]),
            LeftKind::Running => tr("restore.left_running").to_owned(),
        });
    }
    let warnings = done.files.warnings.iter();
    problems.extend(warnings.map(|w| trf("mods.report_warning", &[("warning", w)])));
    let more = problems.len().saturating_sub(SHOWN);
    problems.truncate(SHOWN);
    lines.extend(problems);
    if more > 0 {
        lines.push(trf("mods.and_more", &[("count", &more)]));
    }
    lines.push(tr("restore.untouched").to_owned());
    lines.join("\n")
}

/// The question about the files another program changed (a game updated or
/// installed again): which of the two is the original. Gives the answer when
/// a button is pressed; [`Changed::Leave`] closes the window.
pub fn ask_changed(ui: &mut egui::Ui, files: &[String], enabled: bool) -> Option<Changed> {
    let mut answer = None;
    let title = egui::RichText::new(tr("restore.changed_title"));
    ui.label(title.size(18.0).strong());
    ui.add_space(6.0);
    ui.add(egui::Label::new(tr("restore.changed_text")).wrap());
    ui.add_space(4.0);
    let mut names = files
        .iter()
        .take(SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > SHOWN {
        names.push('\n');
        names += &trf("mods.and_more", &[("count", &(files.len() - SHOWN))]);
    }
    ui.add(
        egui::Label::new(egui::RichText::new(names).color(crate::theme::status(ui, WARN))).wrap(),
    );
    ui.add_space(10.0);
    for (key, hint, choice) in [
        ("restore.accept", "restore.accept_hint", Changed::Accept),
        ("restore.replace", "restore.replace_hint", Changed::Replace),
    ] {
        let button = ui.add_enabled(enabled, egui::Button::new(tr(key)));
        if button.on_hover_text(tr(hint)).clicked() {
            answer = Some(choice);
        }
    }
    if ui.button(tr("restore.leave")).clicked() {
        answer = Some(Changed::Leave);
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::restore::Left;

    /// What is not the original is always said, also when nothing was done.
    #[test]
    fn what_is_left_is_told() {
        let mut done = Restored::default();
        assert!(text(&done).starts_with(tr("restore.nothing")));
        for kind in [
            LeftKind::Changed,
            LeftKind::OldToolkit,
            LeftKind::Failed,
            LeftKind::Running,
        ] {
            done.left.push(Left {
                kind,
                what: format!("thing-{kind:?}"),
            });
        }
        let words = text(&done);
        for kind in ["Changed", "OldToolkit", "Failed"] {
            assert!(words.contains(&format!("thing-{kind}")), "{words}");
        }
        assert!(words.contains(tr("restore.left_running")), "{words}");
    }
}
