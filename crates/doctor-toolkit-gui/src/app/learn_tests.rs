//! The Learn tab without a window: every text and chapter of a lesson is
//! there, steps are ticked by what was done, and the guide opens in the editor.

use super::super::shell_tests::{fixture, frame_of, seen};
use super::super::*;
use super::*;

const SIZE: egui::Vec2 = egui::vec2(1300.0, 850.0);

#[test]
fn every_lesson_has_its_texts_in_both_languages_and_a_chapter() {
    use doctor_toolkit_mods::i18n::table;
    for lesson in LESSONS {
        let mut keys = vec!["title".to_owned(), "time".into(), "intro".into()];
        for step in lesson.steps {
            keys.push(step.id.into());
            keys.push(format!("{}_hint", step.id));
            assert!(!step.go.is_empty());
        }
        for code in ["en", "ru"] {
            for key in &keys {
                let key = format!("learn.{}.{key}", lesson.id);
                assert!(
                    table(code).unwrap().strings.contains_key(&key),
                    "{code}: {key}"
                );
            }
        }
        chapter_exists(lesson.guide);
    }
    chapter_exists("19-project.md#Проект в редакторе");
}

/// The chapter is in the guide, with a heading that starts so.
fn chapter_exists(target: &str) {
    let (rel, heading) = target.split_once('#').unwrap_or((target, ""));
    let note = guide().note(rel).unwrap_or_else(|| panic!("{rel}"));
    assert!(
        note.body()
            .lines()
            .filter(|l| l.starts_with('#'))
            .any(
                |l| heading_anchor(l.trim_start_matches('#')).starts_with(&heading_anchor(heading))
            ),
        "{target}"
    );
}

#[test]
fn the_first_lesson_follows_what_is_done_and_ends() {
    let mut f = fixture("learn-first");
    let ctx = f.ctx.clone();
    let project = f.base.join("My Mod");
    f.app.start_lesson("first");
    let step = |f: &super::super::shell_tests::Fixture| f.app.current_step().map(|(_, s)| s.id);
    assert_eq!(step(&f), Some("game"));
    f.app.learn_tick(&ctx);
    assert_eq!(step(&f), Some("project"), "the game is open already");
    f.app.new_document(&project, false, &ctx).unwrap();
    f.app.learn_tick(&ctx);
    assert_eq!(step(&f), Some("edit"));
    let loc = f.strings();
    f.record_text(loc, 1, "Changed");
    f.app.learn_tick(&ctx);
    assert_eq!(step(&f), Some("play"));

    // A launcher alone is not the game.
    f.app.progress_tick();
    assert_eq!(f.app.progress.tested, None);
    f.app.reach(super::super::project::Milestone::Tested);
    f.app.learn_tick(&ctx);
    assert_eq!(step(&f), Some("pack"));
    // Kept with the project, on this computer.
    f.app.progress = Default::default();
    f.app.progress_tick();
    assert!(f.app.progress.tested.is_some());

    f.app.reach(super::super::project::Milestone::Packaged);
    f.app.learn_tick(&ctx);
    assert_eq!(f.app.settings.lesson, None);
    assert_eq!(f.app.lesson_done(&LESSONS[0]), LESSONS[0].steps.len());
    // Again: from the start, and what is done is ticked at once.
    f.app.start_lesson("first");
    assert_eq!(step(&f), Some("game"));
}

#[test]
fn the_next_step_is_shown_over_the_other_tabs() {
    let mut f = fixture("learn-bar");
    let ctx = f.ctx.clone();
    let title = tr("learn.first.project");
    f.app.start_lesson("first");
    f.app.dock_ops.push(DockOp::ShowPanel(Pane::Welcome));
    for _ in 0..3 {
        frame_of(&ctx, &mut f.app, vec![], SIZE);
    }
    let output = frame_of(&ctx, &mut f.app, vec![], SIZE);
    assert!(!seen(&output, title).is_empty());
    f.app.settings.lesson = None;
    f.app.dock_ops.push(DockOp::ShowPanel(Pane::Welcome));
    frame_of(&ctx, &mut f.app, vec![], SIZE);
    let output = frame_of(&ctx, &mut f.app, vec![], SIZE);
    assert!(seen(&output, tr("learn.open")).is_empty());
}

#[test]
fn the_guide_is_read_and_searched_in_the_editor() {
    let mut f = fixture("learn-guide");
    let ctx = f.ctx.clone();
    f.app.run(Command::UserGuide, &ctx);
    f.app.read_guide("19-project.md#База");
    for _ in 0..3 {
        frame_of(&ctx, &mut f.app, vec![], SIZE);
    }
    assert_eq!(f.app.learn.page.as_deref(), Some("19-project.md"));
    assert_eq!(f.app.learn.seek, None, "scrolled to the heading");
    assert!(!f.app.learn.read("none.md"));
    f.app.learn.search("перебазирование");
    assert!(f.app.learn.hits.iter().any(|h| h.rel == "19-project.md"));
}

#[test]
fn links_between_chapters_stay_in_the_editor_and_find_their_heading() {
    use super::super::knowledge::{Span, spans};
    let mut anchors = 0;
    for note in &guide().notes {
        for line in note.body().lines() {
            for span in spans(line) {
                let Span::Link { target, .. } = span else {
                    continue;
                };
                let Some(chapter) = chapter_of(&note.rel, &target) else {
                    // A chapter that is not there would open a missing file.
                    assert!(
                        target.contains("://") || target.starts_with("../"),
                        "{}: {target}",
                        note.rel
                    );
                    continue;
                };
                anchors += usize::from(chapter.contains('#'));
                chapter_exists(&chapter);
            }
        }
    }
    assert!(anchors > 5);
}

#[test]
fn a_new_project_is_made_by_the_window_and_shows_its_road() {
    use super::super::new_project::Start;
    let mut f = fixture("new-project");
    let ctx = f.ctx.clone();
    f.app.run(Command::ProjectNew, &ctx);
    frame_of(&ctx, &mut f.app, vec![], SIZE);
    let mut form = f.app.windows.new_project.take().expect("the window");
    assert_eq!(form.start, Start::Empty);
    form.parent = f.base.display().to_string();
    form.name = "Мой мод".into();
    f.app.create_project(&form, &ctx);
    assert_eq!(f.app.project_root(), Some(f.base.join("Мой мод")));
    for _ in 0..3 {
        frame_of(&ctx, &mut f.app, vec![], SIZE);
    }
    let output = frame_of(&ctx, &mut f.app, vec![], SIZE);
    for text in ["home.change", "home.try", "home.pack", "home.how"] {
        assert!(!seen(&output, tr(text)).is_empty(), "{text}");
    }
    // The source files are not in the way of a new project.
    assert!(seen(&output, tr("project.pull")).is_empty());
}
