//! A resource shown in several places has one draft (`drafts`).

use doctor_toolkit_mods::i18n::tr;

use super::commands::Command;
use super::details::{Inspector, Pinned};
use super::dock::{self, DockOp, Pane};
use super::shell_tests::{Fixture, fixture, put_view, view_of};
use super::unsaved::{Answer, DraftOf};

/// The places that hold unsaved edits of their own now.
fn holders(f: &Fixture) -> Vec<DraftOf> {
    let mut out: Vec<DraftOf> = (f.app.docs.iter())
        .filter(|(_, d)| d.has_unsaved_edits())
        .map(|(&id, _)| DraftOf::Tab(id))
        .collect();
    let pinned =
        matches!(&f.app.inspectors.main.pinned, Some(Pinned::Resource(d)) if d.has_unsaved_edits());
    if f.app
        .details
        .as_ref()
        .is_some_and(|d| d.has_unsaved_edits())
    {
        out.push(DraftOf::Details);
    }
    if pinned {
        out.push(DraftOf::Pinned(None));
    }
    out
}

/// The strings in a tab with a typed text and in the Details panel.
fn in_two_places(f: &mut Fixture) -> u64 {
    let id = f.type_in_tab("typed");
    let loc = f.strings();
    let doc = f.app.load_doc(loc, None);
    f.app.details = Some(doc);
    f.app.inspect = super::details::Focus::Resource;
    f.app.dock_ops.push(DockOp::ShowPanel(Pane::Details));
    f.app.apply_dock_ops();
    id
}

fn close(f: &mut Fixture, id: u64) {
    let tile = dock::find(f.app.dock.as_ref().unwrap(), |p| p.id() == Some(id)).unwrap();
    f.app.close_tabs(vec![tile]);
    f.frame();
}

/// Whichever place is drawn has the edits, one place at a time; they are
/// asked about and saved once.
#[test]
fn every_place_shows_the_same_edits() {
    let mut f = fixture("draft-shared");
    let id = in_two_places(&mut f);
    let mut seen = Vec::new();
    for _ in 0..3 {
        f.frame();
        assert_eq!(holders(&f).len(), 1, "{:?}", holders(&f));
        seen.extend(holders(&f));
        assert_eq!(f.app.unsaved_documents().len(), 1);
    }
    // The Details panel takes them from the tab, and the tab takes them back.
    let mut doc = f.app.details.take().unwrap();
    f.app.gather_draft(&mut doc);
    f.app.details = Some(doc);
    assert_eq!(holders(&f), [DraftOf::Details]);
    let mut doc = f.app.docs.remove(&id).unwrap();
    f.app.gather_draft(&mut doc);
    f.app.docs.insert(id, doc);
    assert_eq!(holders(&f), [DraftOf::Tab(id)]);
    // Saved from the place that does not hold them.
    let loc = f.strings();
    f.app.save_document(&DraftOf::Details).unwrap();
    assert!(holders(&f).is_empty());
    let table = f.table(loc);
    assert_eq!(table.strings[0][table.find(1).unwrap()], "typed");
    assert_eq!(f.labels().len(), 1, "one edit, recorded once");
}

/// Two copies that went apart were the bug: the second save would take back
/// what the first one recorded.
#[test]
fn an_edit_in_details_goes_on_from_the_tab() {
    let mut f = fixture("draft-goes-on");
    let id = in_two_places(&mut f);
    let mut doc = f.app.details.take().unwrap();
    f.app.gather_draft(&mut doc);
    let (_, view) = doc.views.iter_mut().find(|(n, _)| *n == "text").unwrap();
    let actions = view.save_draft().unwrap();
    assert!(!actions.is_empty(), "the panel has what the tab was given");
    let loc = f.strings();
    let mut more = view_of(&f.table(loc));
    assert!(more.set_text(1, "typed, then more"));
    put_view(&mut doc, more);
    f.app.details = Some(doc);
    f.frame();
    let ctx = f.ctx.clone();
    f.app.run(Command::Save, &ctx);
    let table = f.table(loc);
    assert_eq!(table.strings[0][table.find(1).unwrap()], "typed, then more");
    assert!(!f.unsaved(id) && f.app.unsaved_documents().is_empty());
    assert_eq!(f.labels().len(), 1);
}

/// A tab closed while the Details panel shows the resource: nothing is lost,
/// so nothing is asked.
#[test]
fn a_closed_tab_leaves_its_edits_to_the_panel() {
    let mut f = fixture("draft-close");
    let id = in_two_places(&mut f);
    // The tab has them, whatever was drawn last.
    let mut doc = f.app.docs.remove(&id).unwrap();
    f.app.gather_draft(&mut doc);
    f.app.docs.insert(id, doc);
    close(&mut f, id);
    assert!(!f.app.asks_about_unsaved() && !f.app.docs.contains_key(&id));
    assert_eq!(holders(&f), [DraftOf::Details]);
    assert_eq!(f.app.unsaved_documents().len(), 1);
    // Another resource in the panel: they wait for the next visit.
    let other = f.at(
        doctor_toolkit::testing::LEVEL,
        doctor_toolkit::testing::MATERIAL,
    );
    let doc = f.app.details.take();
    f.app.details = Some(f.app.load_doc(other, doc));
    assert_eq!(f.app.parked.len(), 1);
}

/// Two tabs of one resource closed together: asked once, and nothing goes
/// without the answer.
#[test]
fn two_tabs_closed_together_ask_once() {
    let mut f = fixture("draft-two-tabs");
    let id = f.type_in_tab("typed");
    let loc = f.strings();
    let second = f.app.new_pane_id();
    let doc = f.app.load_doc(loc, None);
    let key = doc.key.as_ref().unwrap().to_string();
    f.app.docs.insert(second, doc);
    f.app
        .dock_ops
        .push(DockOp::Open(Pane::Resource { id: second, key }));
    f.app.apply_dock_ops();
    let tree = f.app.dock.as_ref().unwrap();
    let tiles: Vec<_> = [id, second]
        .iter()
        .map(|&id| dock::find(tree, |p| p.id() == Some(id)).unwrap())
        .collect();
    f.app.close_tabs(tiles);
    f.app.apply_dock_ops();
    assert!(f.app.asks_about_unsaved());
    assert_eq!(f.app.unsaved_documents().len(), 1);
    let ctx = f.ctx.clone();
    f.app.answer_unsaved(Answer::Save, &ctx);
    f.frame();
    assert!(!f.app.asks_about_unsaved() && f.app.docs.is_empty());
    let table = f.table(loc);
    assert_eq!(table.strings[0][table.find(1).unwrap()], "typed");
}

/// The edits of a pinned panel that was not drawn since an edit elsewhere
/// meet that edit before the tab takes them.
#[test]
fn edits_of_a_stale_panel_meet_what_is_recorded() {
    let mut f = fixture("draft-stale");
    let loc = f.strings();
    let mut doc = f.app.load_doc(loc, None);
    let mut view = view_of(&f.table(loc));
    assert!(view.set_text(1, "typed"));
    put_view(&mut doc, view);
    f.app.inspectors.main = Inspector {
        pinned: Some(Pinned::Resource(Box::new(doc))),
        ..Inspector::default()
    };
    let row = f.table(loc).find(1).unwrap();
    f.record_text(loc, row, "elsewhere");
    let mut tab = f.app.load_doc(loc, None);
    f.app.gather_draft(&mut tab);
    assert!(tab.has_unsaved_edits());
    let conflict = tab.conflict.as_ref().expect("the conflict comes along");
    assert!(conflict.conflicts[0].contains("elsewhere"));
    assert!(holders(&f).is_empty());
    let id = f.app.new_pane_id();
    f.app.docs.insert(id, tab);
    let error = f.app.save_document(&DraftOf::Tab(id)).unwrap_err();
    assert_eq!(error, tr("draft.choose"));
}

/// Ctrl+S honours the focused tab even when another view has its draft.
/// Focusing a different, unedited tab keeps those edits unsaved.
#[test]
fn save_active_uses_the_focused_resource() {
    let mut f = fixture("save-focused");
    let id = in_two_places(&mut f);
    let at = f.at(
        doctor_toolkit::testing::LEVEL,
        doctor_toolkit::testing::MESH,
    );
    f.app.open_resource_tab(at);
    f.app.apply_dock_ops();
    assert!(!f.app.enabled(Command::SaveActive));
    f.press(egui::Key::S);
    assert!(f.labels().is_empty());
    assert_eq!(f.app.unsaved_documents().len(), 1);
    let loc = f.strings();
    assert_eq!(f.app.open_resource_tab(loc), id);
    f.app.apply_dock_ops();
    let mut doc = f.app.details.take().unwrap();
    f.app.gather_draft(&mut doc);
    f.app.details = Some(doc);
    assert_eq!(holders(&f), [DraftOf::Details]);
    assert!(f.app.enabled(Command::SaveActive));
    f.press(egui::Key::S);
    assert_eq!(f.labels().len(), 1);
    let table = f.table(loc);
    assert_eq!(table.strings[0][table.find(1).unwrap()], "typed");
    assert!(!f.app.enabled(Command::SaveActive));
    f.app.undo();
    assert!(f.labels().is_empty());
}

/// Save targets the script file. Save All then records both kinds of
/// document, each in its own destination.
#[test]
fn save_shortcuts_separate_script_files_from_resource_edits() {
    use egui::{Event, Key, Modifiers};
    let mut f = fixture("script-and-tab-save");
    let path = f.base.join("graph.json");
    let id = f.type_in_tab("pending");
    let graph = f.app.script_editor.graph().clone();
    f.app.script_editor.load(graph, Some(path.clone()));
    f.app.pending.push(Command::ScriptEditor);
    f.frame();
    f.frame();
    assert!(f.app.front_is(&Pane::Script));
    f.app.script_editor.rename_for_test("first_script");
    let send = |f: &mut Fixture, shift: bool| {
        let modifiers = Modifiers {
            shift,
            ..Modifiers::COMMAND | Modifiers::CTRL
        };
        let keys = [true, false]
            .into_iter()
            .map(|pressed| Event::Key {
                key: Key::S,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            })
            .collect();
        super::shell_tests::frame(&f.ctx, &mut f.app, keys);
    };
    send(&mut f, false);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("first_script")
    );
    assert!(f.labels().is_empty() && f.unsaved(id));
    f.app.script_editor.rename_for_test("second_script");
    send(&mut f, true);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("second_script")
    );
    assert_eq!(f.labels().len(), 1);
    assert!(f.app.unsaved_documents().is_empty());
}
