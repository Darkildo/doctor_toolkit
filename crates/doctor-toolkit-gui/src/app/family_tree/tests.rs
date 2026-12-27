use super::*;
use crate::app::{
    shell_tests::{fixture, frame_of, seen},
    unsaved::DraftOf,
};
use doctor_toolkit::{
    npc::families::{Family, Person},
    resource::simgroup::Guid,
};

pub(super) fn populated() -> FamilyWindow {
    let mut w = FamilyWindow::default();
    w.catalog.families.push(Family {
        hash: CORLEONE,
        kind: Kind::Player,
        name: "corleone".into(),
    });
    w.catalog.people.push(Person {
        sim: Guid([1; 16]),
        template: Guid([2; 16]),
        family: CORLEONE,
        name: "First recruit".into(),
        designer: "NPC_CRW_0001".into(),
        dialogue: None,
        rank: Some(1),
        kind: BaseKind::Recruit,
        specialties: 8,
        weapon: None,
        licence: Some(1),
    });
    let mut tree = w.catalog.draft(CORLEONE);
    tree.add(&w.catalog.people[0]);
    w.set_draft(tree);
    w.open = true;
    w
}

#[test]
fn card_drag_changes_only_the_draft_and_participates_in_the_unsaved_prompt() {
    let mut f = fixture("family-slots");
    f.app.family_tree = populated();
    let size = egui::vec2(1280., 800.);
    for _ in 0..3 {
        f.frame();
    }
    let before = frame_of(&f.ctx, &mut f.app, vec![], size);
    let from = seen(&before, "First recruit")[0].center();
    let to = seen(&before, tr("family.underboss"))[0].center();
    assert_eq!(seen(&before, tr("family.soldier")).len(), 4);
    assert_eq!(seen(&before, tr("family.capo")).len(), 2);
    assert_eq!(seen(&before, &format!("+ {}", tr("family.empty"))).len(), 6);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![egui::Event::PointerMoved(from)],
        vec![press(from, true)],
        vec![egui::Event::PointerMoved(from + egui::vec2(12., 2.))],
        vec![egui::Event::PointerMoved(to)],
        vec![press(to, false)],
    ] {
        frame_of(&f.ctx, &mut f.app, events, size);
    }
    let member = &f.app.family_tree.draft.as_ref().unwrap().members[0];
    assert_eq!((member.rank, member.place), (5, Some(6)));
    assert!(
        f.app
            .unsaved_documents()
            .iter()
            .any(|d| d.of == DraftOf::FamilyTree)
    );
    f.app.discard_document(&DraftOf::FamilyTree);
    assert!(!f.app.family_tree.dirty());
    assert_eq!(
        f.app.family_tree.draft.as_ref().unwrap().members[0].place,
        Some(0)
    );
    assert!(
        f.app
            .workspace
            .as_ref()
            .is_none_or(|ws| ws.operations().is_empty())
    );
}

#[test]
fn family_inspector_fits_small_windows_and_keeps_unresolved_templates() {
    let mut f = fixture("family-small");
    f.app.family_tree = populated();
    f.app.family_tree.catalog.people.clear();
    f.app.family_tree.selected = Some(0);
    let size = egui::vec2(1024., 680.);
    for _ in 0..3 {
        frame_of(&f.ctx, &mut f.app, vec![], size);
    }
    let out = frame_of(&f.ctx, &mut f.app, vec![], size);
    for text in [
        tr("family.recruit"),
        tr("family.active"),
        tr("family.tree"),
        tr("family.export"),
    ] {
        assert!(!seen(&out, text).is_empty(), "missing {text}");
    }
    assert_eq!(f.app.family_tree.draft.as_ref().unwrap().members.len(), 1);
    assert!(!f.app.family_tree.dirty());
}

#[test]
fn unsupported_json_place_and_rank_remain_visible_without_truncation() {
    let mut f = fixture("family-import");
    let mut w = populated();
    let mut draft = w.draft.take().unwrap();
    draft.members[0].rank = u32::MAX;
    draft.members[0].place = Some(u32::MAX);
    let path = f.base.join("import.json");
    draft.export(&path).unwrap();
    w.set_draft(Tree::load(&path).unwrap());
    w.selected = Some(0);
    f.app.family_tree = w;
    for _ in 0..3 {
        f.frame();
    }
    let unchanged = f.app.family_tree.draft.as_ref().unwrap();
    assert_eq!(unchanged, &draft);
    assert_eq!(
        unchanged.check(&f.app.family_tree.catalog, None)[0].problem,
        Problem::MissingPlace
    );
}

#[test]
fn starting_properties_are_staged_only_after_an_explicit_confirmation() {
    use families::recruit::{Preview, Properties};
    let mut f = fixture("family-confirm");
    f.app.family_tree = populated();
    let w = &mut f.app.family_tree;
    w.selected = Some(0);
    let initial = Properties {
        specialties: 4,
        licence: 1,
        weapon: None,
        hired_message: "iMsgRecruitedDemolitions".into(),
    };
    w.preview = Some(Preview {
        designer: "NPC_CRW_0001".into(),
        sim: Guid([1; 16]),
        template: Guid([2; 16]),
        after: Properties {
            specialties: 8,
            hired_message: "iMsgRecruitedArsonist".into(),
            ..initial.clone()
        },
        before: initial,
    });
    let size = egui::vec2(1280., 1000.);
    for _ in 0..3 {
        frame_of(&f.ctx, &mut f.app, vec![], size);
    }
    let before = frame_of(&f.ctx, &mut f.app, vec![], size);
    assert!(!seen(&before, tr("family.preview")).is_empty());
    assert!(!seen(&before, tr("family.arsonist")).is_empty());
    f.app.direct = true;
    f.app.equipment_action(equipment::Action::Stage);
    let w = &mut f.app.family_tree;
    assert_eq!(w.error.as_deref(), Some(tr("family.direct")));
    let mut next = w.draft.clone().unwrap();
    next.members[0].licence = Some(3);
    w.changed(next);
    assert!(w.preview.is_none());
    assert!(
        f.app
            .workspace
            .as_ref()
            .is_none_or(|ws| ws.operations().is_empty())
    );
}

#[test]
fn family_editor_in_both_languages() {
    // Translation state is process-wide. The normal GUI tests run without
    // main(), so setting DOCTOR_TOOLKIT_LANG alone would not switch it.
    const LANG: &str = "DOCTOR_TOOLKIT_TEST_FAMILY_LANGUAGE";
    if let Ok(code) = std::env::var(LANG) {
        assert_eq!(
            doctor_toolkit_mods::i18n::choose_language(Some(&code)),
            code
        );
        card_drag_changes_only_the_draft_and_participates_in_the_unsaved_prompt();
        an_empty_card_targets_the_next_add_button();
        family_inspector_fits_small_windows_and_keeps_unresolved_templates();
        unsupported_json_place_and_rank_remain_visible_without_truncation();
        starting_properties_are_staged_only_after_an_explicit_confirmation();
        return;
    }
    for code in ["en", "ru"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::family_tree::tests::family_editor_in_both_languages",
            ])
            .env(LANG, code)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{code}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn an_empty_card_targets_the_next_add_button() {
    let mut f = fixture("family-target");
    let mut w = populated();
    w.set_draft(w.catalog.draft(CORLEONE));
    f.app.family_tree = w;
    let size = egui::vec2(1280., 800.);
    for _ in 0..3 {
        frame_of(&f.ctx, &mut f.app, vec![], size);
    }
    for text in [tr("family.underboss"), "+"] {
        let out = frame_of(&f.ctx, &mut f.app, vec![], size);
        let pos = seen(&out, text)[0].center();
        frame_of(
            &f.ctx,
            &mut f.app,
            vec![egui::Event::PointerMoved(pos)],
            size,
        );
        for pressed in [true, false] {
            let press = egui::Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            };
            frame_of(&f.ctx, &mut f.app, vec![press], size);
        }
    }
    let member = &f.app.family_tree.draft.as_ref().unwrap().members[0];
    assert_eq!((member.rank, member.place), (5, Some(6)));
}
