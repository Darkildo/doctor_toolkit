//! Long work beside the window (`tasks`): it can be cancelled, what it gives
//! back reaches the place it was asked for, and the window waits with what
//! would take that place away.

use doctor_toolkit::testing as mini;
use doctor_toolkit::workspace::{ChangeState, Workspace};
use doctor_toolkit_mods::i18n::tr;

use super::shell_tests::{Fixture, fixture};
use super::tasks::{Ended, Later, Touches};
use super::*;

/// Every file of the game with its data; not the folder of the editor.
pub(super) fn game_files(f: &Fixture) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut dirs = vec![f.game_dir()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|n| n == "_doctor_toolkit") {
                continue;
            }
            match path.is_dir() {
                true => dirs.push(path),
                false => out.push((path.clone(), std::fs::read(&path).unwrap())),
            }
        }
    }
    out.sort();
    out
}

fn pending(f: &Fixture) -> usize {
    let game = f.app.disk_game().unwrap();
    let ws = f.app.workspace.as_ref().unwrap();
    ws.status(&game).unwrap().count(ChangeState::Pending)
}

/// A task that runs until the test lets it go on.
fn held(f: &mut Fixture) -> std::sync::mpsc::Sender<()> {
    f.app.tasks.in_background = true;
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let started = f.app.run_on_workspace(
        "held".into(),
        Touches::Nothing,
        move |_, _| {
            let _ = wait.recv();
            doctor_toolkit::work::check()
        },
        |_, _| {},
    );
    assert!(started, "{}", f.app.status);
    go
}

/// Apply that is cancelled leaves the game and the edits; the next one
/// writes them.
#[test]
fn a_cancelled_apply_changes_nothing() {
    let mut f = fixture("task-cancel");
    let loc = f.strings();
    f.record_text(loc, 1, "for the game");
    let before = game_files(&f);
    assert_eq!(pending(&f), 1);
    f.app.tasks.in_background = true;
    f.app.apply(false);
    let job = f.app.job.as_ref().expect("the window goes on");
    // Past the point of no return Cancel is refused, and the edits are in.
    let cancelled = job.work.cancel();
    f.wait();
    if cancelled {
        assert_eq!(game_files(&f), before);
        assert_eq!(pending(&f), 1);
        assert!(
            f.app
                .status
                .contains(tr("tasks.apply").trim_end_matches('…'))
        );
    }
    assert!(!f.app.files.is_released(), "the files are open again");
    f.app.tasks.in_background = false;
    f.app.apply(false);
    assert_eq!(pending(&f), 0);
    assert_ne!(game_files(&f), before);
}

/// While a task has the workspace nothing is recorded in it, and what is
/// typed stays typed.
#[test]
fn edits_wait_for_the_task_that_has_the_workspace() {
    let mut f = fixture("task-lent");
    let id = f.type_in_tab("typed");
    let go = held(&mut f);
    assert!(f.app.workspace_mut().is_err());
    assert!(!f.app.save_documents().is_empty());
    assert!(f.unsaved(id));
    f.frame();
    // Another task does not start either.
    assert!(!f.app.can_start_task());
    go.send(()).unwrap();
    f.wait();
    f.frame();
    assert!(f.app.save_documents().is_empty(), "{}", f.app.status);
    assert!(!f.unsaved(id));
    assert_eq!(f.labels().len(), 1);
}

/// Another game or project is not opened under a task: what it gives back
/// would reach the wrong one.
#[test]
fn the_game_and_the_project_stay_until_the_task_ends() {
    let mut f = fixture("task-stay");
    let ctx = f.ctx.clone();
    let first = f.game_dir();
    let project = f.base.join("Mod");
    let go = held(&mut f);
    f.app.open_game(f.base.join("other"), &ctx);
    f.app
        .leave(unsaved::Leave::OpenDocument(project.clone()), &ctx);
    assert!(f.app.new_document(&project, false, &ctx).is_err());
    assert!(!project.exists());
    go.send(()).unwrap();
    f.wait();
    assert_eq!(f.app.game.as_ref().unwrap().root(), first);
    assert!(f.app.document.is_none());
    f.app.new_document(&project, false, &ctx).unwrap();
}

/// The window closes when the task it was asked to leave has stopped.
#[test]
fn closing_the_window_cancels_the_task_and_waits() {
    let mut f = fixture("task-quit");
    let ctx = f.ctx.clone();
    let go = held(&mut f);
    f.app.run(super::commands::Command::Quit, &ctx);
    assert!(!f.app.quitting);
    assert!(f.app.job.as_ref().unwrap().work.is_cancelled());
    f.frame();
    assert!(!f.app.quitting);
    go.send(()).unwrap();
    f.wait();
    assert!(f.app.quitting);
}

/// A task that fails with a panic gives the workspace back as it is on the
/// disk.
#[test]
fn a_panic_does_not_take_the_workspace() {
    let mut f = fixture("task-panic");
    let loc = f.strings();
    f.record_text(loc, 1, "kept");
    let told = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let tell = told.clone();
    f.app.run_on_workspace(
        "panics".into(),
        Touches::Nothing,
        |_, ws| -> doctor_toolkit::Result<()> {
            ws.begin_batch()?;
            panic!("a bug")
        },
        move |_, ended| match ended {
            Ended::Failed(error) => *tell.lock().unwrap() = error,
            other => panic!("{other:?}"),
        },
    );
    assert!(told.lock().unwrap().contains("a bug"));
    assert_eq!(f.labels().len(), 1);
    f.record_text(loc, 0, "and goes on");
    assert_eq!(f.labels().len(), 2, "{}", f.app.status);
    let dir = f.app.workspace_dir().unwrap();
    assert_eq!(Workspace::open(dir).unwrap().head(), 2);
}

/// Direct mode: an edit recorded while a check runs is written after it.
#[test]
fn direct_edits_are_written_after_the_task() {
    let mut f = fixture("task-direct");
    f.app.direct = true;
    f.app.tasks.in_background = true;
    let (go, wait) = std::sync::mpsc::channel::<()>();
    f.app.run_task(
        "a check".into(),
        Touches::Nothing,
        move || Ok(wait.recv().is_ok()),
        |_, _| {},
    );
    let loc = f.strings();
    f.record_text(loc, 1, "direct");
    assert_eq!(f.labels().len(), 1);
    assert_eq!(pending(&f), 1);
    go.send(()).unwrap();
    f.wait();
    assert_eq!(pending(&f), 0);
}

/// A window that was closed or asks for something else does not get the
/// answer to its old question.
#[test]
fn a_result_nobody_waits_for_is_dropped() {
    let mut f = fixture("task-later");
    f.app.tasks.in_background = true;
    let mut asked = f.app.run_for("one".into(), || Ok(1));
    assert!(f.app.run_for("two".into(), || Ok(2)).is_none());
    f.wait();
    assert!(matches!(Later::take(&mut asked), Some(Ended::Done(1))));
    assert!(asked.is_none() && Later::take(&mut asked).is_none());
    drop(f.app.run_for("three".into(), || Ok(3)));
    f.wait();
    let mesh = f.at(mini::LEVEL, mini::MESH);
    f.app.model_import_for_test(mesh, f.base.join("none.glb"));
    f.app.model_import.forget();
    f.wait();
    f.frame();
    assert!(!f.app.model_import_has_plan_for_test());
}
