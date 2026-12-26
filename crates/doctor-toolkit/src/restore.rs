//! The one command "put the game back as it was": for everything any part of
//! the toolkit wrote into the game folder, whoever asks for it — the editor,
//! the mod manager, the command line or an AI client.
//!
//! The game files (streams, tables of contents, movies, archives) go back as
//! one write ([`crate::workspace::restore`]). The other things a player can
//! get from the toolkit are files of their own next to them: the code of
//! mods, what a launch that was killed left behind, the modules for crash
//! reports and graphics. Each of them is taken away when it is as the
//! toolkit wrote it.
//!
//! What cannot be put back, or is not the toolkit's to touch, is said
//! ([`Restored::left`]): a person who asks for the original game must not
//! believe to have it when a file differs.

use std::path::Path;

use crate::game::{BACKUP_DIR, GameInstance, SET_ASIDE_DIR};
use crate::mods::{self, ModManager, integrity, native};
use crate::workspace::ledger::Ledger;
use crate::workspace::restore::{RestoreOptions, RestoreReport, restore_with};
use crate::workspace::{FileStamp, originals};
use crate::{Result, crash, live, play};

/// What to do with the files somebody else changed since they were backed up
/// (a game that was updated or installed again).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Changed {
    /// Leave them as they are and tell of them: the person decides.
    #[default]
    Leave,
    /// They are the originals of the game as it is now; the backups are kept
    /// aside.
    Accept,
    /// The backups are the originals; the changed files are kept aside.
    Replace,
}

/// What [`everything`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Restored {
    /// The files of the game.
    pub files: RestoreReport,
    /// Files taken as the originals as they are ([`Changed::Accept`]).
    pub accepted: Vec<String>,
    /// Where the backups they had are kept, relative to the game folder.
    pub kept_in: Option<String>,
    /// Other files of the toolkit taken out of the game folder, or put back
    /// as they were: what they are.
    pub others: Vec<String>,
    /// What is not as in the original game, and why.
    pub left: Vec<Left>,
}

/// Something that is not put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub kind: LeftKind,
    /// What it is: a relative path, or the reason.
    pub what: String,
}

/// Why it is not put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeftKind {
    /// Changed by somebody else after the toolkit backed it up: left as it
    /// is. To be taken as the original, or replaced by the backup.
    Changed,
    /// The old toolkit changed it and this one has no backup: its backups
    /// can be taken over ([`integrity::adopt_old_backups`]).
    OldToolkit,
    /// Could not be done: the reason.
    Failed,
    /// The game is running: the files of a launch are left until it ends.
    Running,
}

impl Restored {
    /// Whether every file the toolkit knows about is as in the original game.
    pub fn is_whole(&self) -> bool {
        self.left.is_empty() && self.files.warnings.is_empty()
    }

    /// Whether files that somebody else changed wait for a decision.
    pub fn asks_about_changed(&self) -> bool {
        !self.files.changed.is_empty()
    }
}

/// What a restore never touches, for the person who reads its result.
pub const NOT_TOUCHED: &str = "saved games, the settings of the game and of the graphics driver, \
     and files other programs put into the game folder are not touched. The mods stay installed \
     and the edits stay in their workspaces: neither is in the game any more";

/// Puts back everything the toolkit wrote into the game folder; see the
/// module description. The game files are restored first; what fails after
/// that is told and does not stop the rest.
pub fn everything(game: &GameInstance, changed: Changed) -> Result<Restored> {
    let running = !play::game_processes().is_empty();
    everything_with(game, changed, running)
}

fn everything_with(game: &GameInstance, changed: Changed, running: bool) -> Result<Restored> {
    let mut out = Restored::default();
    crate::work::stage(crate::work::Stage::Reading, 0);
    if changed == Changed::Accept {
        let report = originals::accept(game)?;
        out.files = report.restored;
        out.accepted = report.accepted;
        out.kept_in = report.kept_in;
    } else {
        let options = RestoreOptions {
            replace_changed: changed == Changed::Replace,
        };
        out.files = restore_with(game, options)?;
    }
    // The rest finishes also when no game file was to be put back.
    crate::work::no_return()?;
    let root = game.root();
    let changed = out.files.changed.iter();
    out.left.extend(changed.map(|rel| Left {
        kind: LeftKind::Changed,
        what: rel.clone(),
    }));
    if root.join(mods::MODS_DIR).is_dir() {
        match ModManager::open(game).and_then(|manager| native::remove_all(&manager)) {
            Ok(code) => {
                out.others.extend(code.removed);
                let failed = code.warnings.into_iter();
                out.left.extend(failed.map(failed_with));
            }
            Err(error) => out
                .left
                .push(failed_with(format!("the code of mods: {error}"))),
        }
    }
    if running {
        out.left.push(Left {
            kind: LeftKind::Running,
            what: "the game is running: the files of its launch go when it ends".into(),
        });
    } else {
        launch_files(root, &mut out);
    }
    old_toolkit(game, &mut out)?;
    Ok(out)
}

/// Whether there may be something to put back in the game of `root`: a
/// backup, or a file the toolkit is known to have written. A list that
/// cannot be read counts: the restore says what is wrong with it.
pub fn is_needed(root: &Path) -> bool {
    let mut backups = Vec::new();
    let _ = crate::game::collect_files(&root.join(BACKUP_DIR), "", &mut backups);
    !backups.is_empty() || Ledger::load(root).map_or(true, |ledger| !ledger.files.is_empty())
}

fn failed_with(what: String) -> Left {
    Left {
        kind: LeftKind::Failed,
        what,
    }
}

/// The files a launch puts into the game folder and takes away again: there
/// only when the program was killed while the game ran, or because the
/// player keeps them there.
fn launch_files(root: &Path, out: &mut Restored) {
    type Step = (&'static str, fn(&Path) -> Result<bool>);
    let steps: [Step; 5] = [
        ("cmd.txt", play::start::restore_stale),
        ("scripts/doctor_live.asi", live::restore_stale),
        (
            "scripts/doctor_render.asi",
            play::render::uninstall_permanent,
        ),
        ("d3d9.dll (DXVK)", play::dxvk::restore_stale),
        ("scripts/doctor_crash.asi", crash::remove),
    ];
    for (what, step) in steps {
        match step(root) {
            Ok(true) => out.others.push(what.to_owned()),
            Ok(false) => {}
            Err(error) => out.left.push(failed_with(format!("{what}: {error}"))),
        }
    }
}

/// Files the old toolkit patched, as far as its backups tell.
fn old_toolkit(game: &GameInstance, out: &mut Restored) -> Result<()> {
    for file in game.streams().iter().chain(game.tocs()) {
        let old = integrity::old_backup_path(game, file);
        if old.is_file() && file.path.is_file() && !FileStamp::same_files(&old, &file.path)? {
            out.left.push(Left {
                kind: LeftKind::OldToolkit,
                what: file.rel_path.clone(),
            });
        }
    }
    Ok(())
}

/// Lines for the command line and for logs; the windows have words of their
/// own.
pub fn lines(restored: &Restored) -> Vec<String> {
    let mut out = Vec::new();
    let files = &restored.files;
    out.extend(files.restored.iter().map(|p| format!("restored {p}")));
    out.extend(files.removed.iter().map(|p| format!("removed {p}")));
    let accepted = restored.accepted.iter();
    out.extend(accepted.map(|p| format!("taken as the original: {p}")));
    if let Some(place) = &restored.kept_in {
        out.push(format!("the earlier originals are kept in {place}"));
    }
    out.extend(restored.others.iter().map(|p| format!("removed {p}")));
    out.extend(files.warnings.iter().map(|w| format!("warning: {w}")));
    for left in &restored.left {
        out.push(match left.kind {
            LeftKind::Changed => format!(
                "not restored: {} was changed by another program since it was backed up (the \
                 game updated or installed again?); it is left as it is",
                left.what
            ),
            LeftKind::OldToolkit => format!(
                "not restored: {} is changed by the old toolkit; take over its backups \
                 (`doctor-toolkit mods import-old`) and restore again",
                left.what
            ),
            LeftKind::Failed | LeftKind::Running => format!("not restored: {}", left.what),
        });
    }
    if restored.asks_about_changed() {
        out.push(format!(
            "the changed files are either the originals of the game as it is now — take them \
             with `restore --accept-changed` — or are to be replaced by the backups with \
             `restore --replace-changed` (they are kept in {SET_ASIDE_DIR} then)"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::{fake_game_with_files, snapshot};
    use crate::workspace::{ApplyOptions, Workspace, game_tests::record_all};
    use std::fs;

    /// What the launches and the player's own choices leave goes with the
    /// game files; what is somebody else's stays and is told.
    #[test]
    fn everything_of_the_toolkit_goes_and_the_rest_is_told() {
        let (dir, game) = fake_game_with_files();
        let root = dir.path();
        fs::write(root.join("cmd.txt"), "-mine").unwrap();
        let pristine = snapshot(root);
        let mut ws = Workspace::for_game(&game, None).unwrap();
        record_all(&mut ws, &game, "text");
        ws.apply(&game, ApplyOptions::default()).unwrap();
        let module = b"MZ a module";
        play::render::install_permanent(root, module, &Default::default()).unwrap();
        crash::install(root, module).unwrap();
        // Launches that were killed.
        let live = live::ModuleInstall::write(root, module, &Default::default()).unwrap();
        std::mem::forget(live);
        let options = play::start::StartOptions {
            streams: vec!["gf2/level".into()],
            ..Default::default()
        };
        std::mem::forget(play::start::CmdFile::write(root, &options).unwrap());

        // While the game runs its own files stay.
        let running = everything_with(&game, Changed::Leave, true).unwrap();
        assert_eq!(running.left[0].kind, LeftKind::Running);
        assert!(root.join("scripts/doctor_live.asi").is_file());
        let done = everything_with(&game, Changed::Leave, false).unwrap();
        assert!(done.is_whole(), "{done:?}");
        assert_eq!(done.others.len(), 4, "{done:?}");
        assert_eq!(snapshot(root), pristine);
        // The choice of the player about crash reports is not changed.
        assert!(!crash::disabled(root));

        // A module that is not the toolkit's stays, and the old toolkit's
        // files are named.
        fs::create_dir_all(root.join("scripts")).unwrap();
        fs::write(root.join("scripts/doctor_crash.asi"), "theirs").unwrap();
        fs::create_dir_all(root.join("_toolkit/backups/gf2")).unwrap();
        fs::write(root.join("_toolkit/backups/gf2/level.str"), "old").unwrap();
        let done = everything_with(&game, Changed::Leave, false).unwrap();
        let kinds: Vec<LeftKind> = done.left.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, [LeftKind::Failed, LeftKind::OldToolkit], "{done:?}");
        assert!(root.join("scripts/doctor_crash.asi").is_file());
    }
}
