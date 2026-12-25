//! No write into the game may lose an original or stay half done: every
//! step that changes the disk fails once, and kills the program once, in
//! writes that have everything in them — streams, a created stream, tables
//! of contents, a movie, the archives and executable code; several programs
//! write at once; the folders of the owners go away; the game is replaced.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use super::manager::ModApplyOptions;
use super::native::{self, Answer, NativeHost, NativeState};
use super::*;
use crate::fault::{self, Plan};
use crate::game::write::{JOURNAL_FILE, unfinished};
use crate::game::{BACKUP_DIR, GameInstance, SET_ASIDE_DIR, UNDO_DIR};
use crate::workspace::game_tests::{CREATED, record_all};
use crate::workspace::ledger::{LEDGER_FILE, Ledger};
use crate::workspace::originals;
use crate::workspace::restore::{RestoreOptions, restore_originals, restore_with};
use crate::workspace::tests::{LEVEL, MESH, edit, fake_game_with_files, snapshot, stream};
use crate::workspace::{ApplyOptions, GameLock, Workspace};

type Files = BTreeMap<String, Vec<u8>>;

/// A game with everything set up for a write, on disk so that a child
/// process can do it.
struct Scene {
    root: PathBuf,
    /// Where the workspace, the mods and the files of the toolkit are.
    other: PathBuf,
    _dirs: Vec<tempfile::TempDir>,
}

/// The writes that are broken off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// The first write of the mods, with the code one of them needs.
    Mods,
    /// Other mods over the ones in the game.
    ModsAgain,
    ModsBack,
    /// A workspace in another folder.
    Workspace,
    WorkspaceBack,
    /// Everything back, with the folder of the workspace gone.
    Restore,
    /// The files of a new game as the originals.
    Accept,
    /// Installs the package `m.zip`; writes nothing into the game.
    Install,
}

const OPS: [Op; 7] = [
    Op::Mods,
    Op::ModsAgain,
    Op::ModsBack,
    Op::Workspace,
    Op::WorkspaceBack,
    Op::Restore,
    Op::Accept,
];

impl Scene {
    fn workspace(&self) -> PathBuf {
        self.other.join("ws")
    }

    fn game(&self) -> GameInstance {
        GameInstance::open(&self.root).unwrap()
    }

    fn new(op: Op) -> (Self, Files) {
        let (game, instance) = fake_game_with_files();
        let other = tempfile::tempdir().unwrap();
        let scene = Self {
            root: game.path().to_owned(),
            other: other.path().to_owned(),
            _dirs: vec![game, other],
        };
        let pristine = snapshot(&scene.root);
        match op {
            Op::Mods | Op::ModsAgain | Op::ModsBack => {
                native::tests::host(&scene.other);
                scene.build(&instance, "2.0");
                scene.install(&instance, "1.0");
                if op != Op::Mods {
                    scene.run(Op::Mods).unwrap();
                }
                if op == Op::ModsAgain {
                    scene.install_built(&instance, "2.0");
                }
            }
            _ => {
                let mut ws = Workspace::create(scene.workspace(), &instance).unwrap();
                record_all(&mut ws, &instance, "text");
                if op != Op::Workspace {
                    scene.run(Op::Workspace).unwrap();
                }
            }
        }
        if op == Op::Accept {
            // Another version of the game over it.
            let level = new_level(&pristine["gf2/level.str"]);
            fs::write(scene.root.join("gf2/level.str"), level).unwrap();
        }
        if op == Op::Restore {
            fs::remove_dir_all(scene.workspace()).unwrap();
        }
        (scene, pristine)
    }

    /// Installs a mod that changes everything a mod can, code included.
    /// `tag` is its version and what it writes.
    fn install(&self, game: &GameInstance, tag: &str) {
        self.build(game, tag);
        self.install_built(game, tag);
    }

    /// Makes the mod: on the game without mods, like its author does.
    fn build(&self, game: &GameInstance, tag: &str) {
        let dir = self.other.join(tag);
        let mut ws = Workspace::create(dir.join("ws"), game).unwrap();
        record_all(&mut ws, game, tag);
        let modules = [("a.asi", tag), ("b.asi", tag)];
        let info = native::tests::info("all", tag, native::tests::code(&modules, true));
        let out = dir.join("all.zip");
        build_from_workspace(&ws, &info, None, None, &out).unwrap();
    }

    fn install_built(&self, game: &GameInstance, tag: &str) {
        let out = self.other.join(tag).join("all.zip");
        let mut mods = self.mods(game);
        mods.install_file(game, &out, true).unwrap();
        native::set_consent(&mods, "all", Some(Answer::Code)).unwrap();
    }

    fn host(&self) -> NativeHost {
        NativeHost {
            edition: Ok(()),
            loader: None,
            platform_binary: Some(self.other.join(native::PLATFORM_FILE)),
            loader_binary: Some(self.other.join(native::LOADER_BINARY)),
        }
    }

    fn mods(&self, game: &GameInstance) -> ModManager {
        native::tests::open(game, &self.host())
    }

    /// Does `op` the way a program that has just been started does.
    fn run(&self, op: Op) -> crate::Result<()> {
        let game = GameInstance::open(&self.root)?;
        match op {
            Op::Mods | Op::ModsAgain => {
                let mut mods = ModManager::open(&game)?;
                mods.set_native_host(self.host());
                mods.apply(&game, ModApplyOptions::default()).map(drop)
            }
            Op::ModsBack => {
                let mut mods = ModManager::open(&game)?;
                mods.set_native_host(self.host());
                mods.unapply(&game, false).map(drop)
            }
            Op::Workspace => Workspace::open(self.workspace())?
                .apply(&game, ApplyOptions::default())
                .map(drop),
            Op::WorkspaceBack => Workspace::open(self.workspace())?
                .unapply(&game, false)
                .map(drop),
            Op::Restore => restore_originals(&game).map(drop),
            Op::Accept => originals::accept(&game).map(drop),
            Op::Install => ModManager::open(&game)?
                .install_file(&game, &self.other.join("m.zip"), true)
                .map(drop),
        }
    }

    /// What is known about the game files: the records and the backups.
    fn records(&self) -> Files {
        let mut out = Files::new();
        let mut add = |path: PathBuf| {
            if let Ok(data) = fs::read(&path) {
                out.insert(path.display().to_string(), data);
            }
        };
        add(manager::applied_path(&self.root));
        add(mods_dir(&self.root).join("native.json"));
        add(self.workspace().join("applied.json"));
        add(self.root.join(LEDGER_FILE));
        let backups = self.root.join(BACKUP_DIR);
        if backups.is_dir() {
            for (rel, data) in snapshot(&backups) {
                out.insert(format!("backup of {rel}"), data);
            }
        }
        out
    }

    /// Runs `op` in a process of its own that dies at the point `at`, or
    /// waits there while the file `pause` exists.
    fn child(&self, op: Op, at: u64, pause: Option<&Path>) -> Child {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "mods::safety_tests::child", "--test-threads=1"])
            .env(CHILD, format!("{op:?}"))
            .env("SCENE_GAME", &self.root)
            .env("SCENE_OTHER", &self.other)
            .env(fault::KILL_AT, at.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(pause) = pause {
            command.env(fault::PAUSE, pause);
        }
        command.spawn().unwrap()
    }
}

const CHILD: &str = "DOCTOR_TOOLKIT_SCENE";

/// The other side of [`Scene::child`]; alone it does nothing.
#[test]
fn child() {
    let Ok(name) = std::env::var(CHILD) else {
        return;
    };
    let folder = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
    let scene = Scene {
        root: folder("SCENE_GAME"),
        other: folder("SCENE_OTHER"),
        _dirs: Vec::new(),
    };
    let mut ops = OPS.into_iter().chain([Op::Install]);
    let op = ops.find(|op| format!("{op:?}") == name);
    fault::arm_from_env();
    let result = scene.run(op.unwrap());
    std::process::exit(i32::from(result.is_err()));
}

/// `level` as another version of the game has it.
fn new_level(level: &[u8]) -> Vec<u8> {
    use crate::container::ustream::{Replacement, Storage, StreamLayout, rebuild};
    let layout = StreamLayout::parse(level).unwrap();
    let change = Replacement {
        index: MESH,
        data: &[0x77; 4000],
        storage: Storage::Raw,
    };
    rebuild(level, &layout, &[change]).unwrap()
}

/// The next program: takes the lock, and with it undoes what is unfinished.
fn next_start(scene: &Scene, at: &str) {
    drop(GameLock::acquire(&scene.root).unwrap_or_else(|e| panic!("{at}: {e}")));
    assert!(unfinished(&scene.root).is_none(), "{at}");
    let game = scene.game();
    let left = interrupted_writes(&game).unwrap();
    assert!(left.is_empty(), "{at}: {left:?}");
}

/// Everything can still be put back, whatever happened before.
fn restores(scene: &Scene, op: Op, pristine: &Files, at: &str) {
    let report = restore_originals(&scene.game()).unwrap_or_else(|e| panic!("{at}: {e}"));
    native::remove_all(&scene.mods(&scene.game())).unwrap();
    let mut expected = pristine.clone();
    if op == Op::Accept {
        let level = new_level(&pristine["gf2/level.str"]);
        expected.insert("gf2/level.str".into(), level);
    } else {
        assert_eq!(report.warnings, Vec::<String>::new(), "{at}");
    }
    let mut files = snapshot(&scene.root);
    // The temporary files of code are left for an hour: a module of the
    // toolkit may be being written without the lock.
    let code = |path: &str| {
        let temp = path.strip_suffix(crate::atomic::TEMP_SUFFIX);
        temp.is_some_and(|name| name.contains(".asi.") || name.contains(".dll."))
    };
    files.retain(|path, _| !code(path));
    assert_same(&files, &expected, at);
    assert!(!scene.root.join(UNDO_DIR).exists(), "{at}");
    // Nothing is left to put back, for anyone; what the toolkit wrote into a
    // file that is another one now stays known until it is decided about.
    let ledger = Ledger::load(&scene.root).unwrap();
    assert!(ledger.writers.is_empty(), "{at}: {ledger:?}");
    let known: Vec<&String> = ledger.files.keys().collect();
    assert_eq!(known, report.changed.iter().collect::<Vec<_>>(), "{at}");
}

/// The files of the game without the temporary ones a killed program left:
/// nothing reads them, and the next write takes them away.
fn game_files(root: &Path) -> Files {
    let mut files = snapshot(root);
    files.retain(|path, _| !path.ends_with(crate::atomic::TEMP_SUFFIX));
    files
}

fn assert_same(now: &Files, expected: &Files, at: &str) {
    let differs = |a: &Files, b: &Files| -> Vec<String> {
        let names = a.iter().filter(|(name, data)| b.get(*name) != Some(data));
        names.map(|(name, _)| name.clone()).collect()
    };
    let (new, old) = (differs(now, expected), differs(expected, now));
    assert!(new.is_empty() && old.is_empty(), "{at}: {new:?} {old:?}");
}

/// The files of the game once `op` is done.
fn done(op: Op) -> Files {
    let (scene, _) = Scene::new(op);
    scene.run(op).unwrap();
    snapshot(&scene.root)
}

/// Runs `test` for every operation, side by side: most of the time goes
/// into flushing files.
fn for_every_op(test: impl Fn(Op) + Sync) {
    std::thread::scope(|scope| {
        for op in OPS {
            let test = &test;
            scope.spawn(move || test(op));
        }
    });
}

/// One step fails: the operation fails as a whole and nothing at all is
/// changed, not even what is written about the files.
#[test]
fn a_failure_of_any_step_changes_nothing() {
    for_every_op(|op| {
        let after = done(op);
        let (mut scene, mut pristine) = Scene::new(op);
        for n in 1.. {
            let at = format!("{op:?} failing at {n}");
            let (files, records) = (snapshot(&scene.root), scene.records());
            fault::arm(Some(Plan::Fail(n)));
            let result = scene.run(op);
            let passed = fault::arm(None);
            if passed < n {
                assert!(n > 25, "{at}: that is all there is to fail");
                assert!(result.is_ok(), "{at}");
                break;
            }
            let put_back = op == Op::Accept && snapshot(&scene.root) == after;
            if result.is_err() && !put_back {
                // The other files of an owner may be ahead: only those of
                // the game and what is known of them count.
                assert_same(&snapshot(&scene.root), &files, &at);
                assert_same(&scene.records(), &records, &at);
                assert!(!scene.root.join(JOURNAL_FILE).exists(), "{at}");
            } else {
                // Only tidying up failed, or the second of two writes.
                let (mut now, mut after) = (snapshot(&scene.root), after.clone());
                if op == Op::ModsBack {
                    // Code that cannot be taken away does not keep the
                    // game's own files from coming back.
                    let game_file =
                        |path: &String| !path.ends_with(".asi") && !path.ends_with(".dll");
                    now.retain(|path, _| game_file(path));
                    after.retain(|path, _| game_file(path));
                }
                assert_same(&now, &after, &at);
                next_start(&scene, &at);
                restores(&scene, op, &pristine, &at);
                (scene, pristine) = Scene::new(op);
            }
        }
        restores(&scene, op, &pristine, &format!("{op:?}"));
    });
}

/// The state after a write that was broken off for good and the start of
/// the next program: before or after, never in between.
fn whole(scene: &Scene, before: &(Files, Files), after: &Files, failed: bool, at: &str) {
    next_start(scene, at);
    let now = game_files(&scene.root);
    if now == before.0 {
        let mut records = scene.records();
        records.retain(|path, _| !path.ends_with(crate::atomic::TEMP_SUFFIX));
        assert_same(&records, &before.1, at);
    } else {
        assert!(!failed, "{at}: it failed and it is written");
        assert_same(&now, after, at);
    }
}

/// From some step on nothing works any more, undoing neither: the next
/// program puts the files back.
#[test]
fn a_disk_that_goes_away_leaves_a_whole_game() {
    for_every_op(|op| {
        let after = done(op);
        for n in (1..).step_by(3) {
            let at = format!("{op:?} without a disk from {n}");
            let (scene, pristine) = Scene::new(op);
            let before = (snapshot(&scene.root), scene.records());
            fault::arm(Some(Plan::FailFrom(n)));
            let result = scene.run(op);
            let passed = fault::arm(None);
            // Taking new originals is two writes: the first puts back what
            // the toolkit wrote.
            let failed = result.is_err() && op != Op::Accept;
            whole(&scene, &before, &after, failed, &at);
            restores(&scene, op, &pristine, &at);
            if passed < n {
                break;
            }
        }
    });
}

/// The program is killed at any step (as good as a power cut: every step is
/// on the disk before the next): the next one finds the game before or
/// after the write, and the originals can be put back.
#[test]
fn a_program_killed_at_any_step_leaves_a_whole_game() {
    for_every_op(|op| {
        let after = done(op);
        for n in 1.. {
            let at = format!("{op:?} killed at {n}");
            let (scene, pristine) = Scene::new(op);
            let before = (snapshot(&scene.root), scene.records());
            let code = scene.child(op, n, None).wait().unwrap().code();
            if code == Some(0) {
                assert!(n > 25, "{at}: that is all there is to kill");
                assert_same(&snapshot(&scene.root), &after, &at);
                break;
            }
            assert_eq!(code, Some(fault::KILLED), "{at}");
            whole(&scene, &before, &after, false, &at);
            restores(&scene, op, &pristine, &at);
        }
    });
}

/// The program that undoes the write is killed too, at any step of that.
#[test]
fn undoing_can_be_killed_and_repeated() {
    let op = Op::ModsAgain;
    std::thread::scope(|scope| {
        for start in 0..4 {
            scope.spawn(move || {
                for n in (20 + start * 5..).step_by(20) {
                    for m in (1..).step_by(2) {
                        let at = format!("killed at {n}, then at {m}");
                        let (scene, _) = Scene::new(op);
                        let before = (snapshot(&scene.root), scene.records());
                        let code = scene.child(op, n, None).wait().unwrap().code();
                        if code == Some(0) {
                            return;
                        }
                        fault::arm(None);
                        let was_unfinished = unfinished(&scene.root).is_some();
                        // Restoring undoes the unfinished write first.
                        let code = scene.child(Op::ModsBack, m, None).wait().unwrap().code();
                        if code == Some(0) || !was_unfinished {
                            break;
                        }
                        if unfinished(&scene.root).is_some() {
                            whole(&scene, &before, &before.0, true, &at);
                        } else {
                            next_start(&scene, &at);
                            break;
                        }
                    }
                }
            });
        }
    });
}

/// Another program writes: nobody else writes, restores or sees it as
/// broken off; afterwards everybody knows who has the game (W19).
#[test]
fn two_programs_do_not_write_into_one_game() {
    let (scene, pristine) = Scene::new(Op::Workspace);
    let game = scene.game();
    let mut mods = scene.mods(&game);
    let mine = tempfile::tempdir().unwrap();
    let mut own = Workspace::create(mine.path().join("own"), &game).unwrap();
    own.set_resources(&game, "e", stream(&game, LEVEL), &[edit(MESH, vec![3; 90])])
        .unwrap();
    build_from_workspace(&own, &plain("own"), None, None, &mine.path().join("m.zip")).unwrap();
    mods.install_file(&game, &mine.path().join("m.zip"), true)
        .unwrap();

    // Past the middle of all its steps: files are being put in place.
    let (twin, _) = Scene::new(Op::Workspace);
    fault::arm(None);
    twin.run(Op::Workspace).unwrap();
    let steps = fault::arm(None);
    let pause = scene.other.join("pause");
    let mut child = scene.child(Op::Workspace, steps * 2 / 3, Some(&pause));
    while !pause.exists() {
        assert!(child.try_wait().unwrap().is_none(), "it waits there");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let half = snapshot(&scene.root);
    assert!(unfinished(&scene.root).is_some(), "in the middle of it");
    let results = [
        mods.apply(&game, ModApplyOptions::default()).map(drop),
        own.apply(&game, ApplyOptions::default()).map(drop),
        restore_originals(&game).map(drop),
        originals::accept(&game).map(drop),
    ];
    for result in results {
        let error = result.unwrap_err().to_string();
        assert!(error.contains("being written by"), "{error}");
    }
    assert_same(&snapshot(&scene.root), &half, "nothing is touched");
    fs::remove_file(&pause).unwrap();
    assert!(child.wait().unwrap().success());

    // The workspace is in a folder of its own: known all the same.
    let written = snapshot(&scene.root);
    // Named as a person writes it, without the `\\?\` of Windows.
    let other = crate::project::paths::real_path(&scene.other);
    let other = other.to_str().unwrap();
    let error = mods.apply(&game, ModApplyOptions::default()).unwrap_err();
    let error = error.to_string();
    assert!(error.contains(other), "{error}");
    assert!(!error.contains(r"\\?\"), "{error}");
    let error = own.apply(&game, ApplyOptions::default()).unwrap_err();
    let error = error.to_string();
    assert!(error.contains(other), "{error}");
    assert_same(&snapshot(&scene.root), &written, "refused");
    restore_originals(&game).unwrap();
    assert_same(&snapshot(&scene.root), &pristine, "restored");
    // Its own record is emptied too: nothing is held, nothing is lost.
    let ws = Workspace::open(scene.workspace()).unwrap();
    assert!(ws.held_streams(&game).unwrap().is_empty());
    assert!(ws.changes().count() > 0);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
}

fn plain(id: &str) -> ModInfo {
    ModInfo {
        id: id.to_owned(),
        name: id.to_owned(),
        version: "1.0".into(),
        ..Default::default()
    }
}

/// Several programs start at one moment, with workspaces in different
/// folders and with mods. Whoever came first, the originals come back.
#[test]
fn a_race_of_programs_loses_nothing() {
    for round in 0..8 {
        let (scene, pristine) = Scene::new(Op::Workspace);
        let (mods_scene, _) = {
            let other = tempfile::tempdir().unwrap();
            native::tests::host(other.path());
            let rival = Scene {
                root: scene.root.clone(),
                other: other.path().to_owned(),
                _dirs: vec![other],
            };
            rival.install(&scene.game(), "3.0");
            (rival, ())
        };
        let second = {
            let other = tempfile::tempdir().unwrap();
            let game = scene.game();
            let mut ws = Workspace::create(other.path().join("ws"), &game).unwrap();
            record_all(&mut ws, &game, "second");
            Scene {
                root: scene.root.clone(),
                other: other.path().to_owned(),
                _dirs: vec![other],
            }
        };
        let children: Vec<_> = (0..2)
            .flat_map(|_| {
                [
                    scene.child(Op::Workspace, 0, None),
                    mods_scene.child(Op::Mods, 0, None),
                    second.child(Op::Workspace, 0, None),
                ]
            })
            .collect();
        let codes: Vec<_> = children
            .into_iter()
            .map(|mut c| c.wait().unwrap().code())
            .collect();
        let at = format!("round {round}: {codes:?}");
        assert!(codes.contains(&Some(0)), "{at}");
        // Exactly one owner has the game.
        let ledger = Ledger::load(&scene.root).unwrap();
        assert_eq!(ledger.writers.len(), 1, "{at}: {:?}", ledger.writers);
        restores(&scene, Op::Restore, &pristine, &at);
    }
}

/// The folder of a workspace that wrote is moved, copied or deleted.
#[test]
fn a_workspace_that_went_away_is_put_back() {
    let moves: [fn(&Path); 3] = [
        |ws| fs::rename(ws, ws.with_file_name("moved")).unwrap(),
        |ws| fs::remove_dir_all(ws).unwrap(),
        // Another workspace in its place.
        |ws| {
            fs::rename(ws, ws.with_file_name("moved")).unwrap();
            fs::create_dir(ws).unwrap();
            fs::write(ws.join("identity"), "0123456789abcdef").unwrap();
            fs::write(ws.join("applied.json"), "{\"streams\":{}}").unwrap();
        },
    ];
    for (case, go_away) in moves.into_iter().enumerate() {
        let (scene, pristine) = Scene::new(Op::WorkspaceBack);
        go_away(&scene.workspace());
        let game = scene.game();
        assert!(ensure_workspace_not_in_game(&game).is_err(), "case {case}");
        let report = integrity::check(&game, Default::default(), |_, _| {}).unwrap();
        let level = report.files.iter().find(|f| f.rel_path == "gf2/level.str");
        assert_eq!(
            level.unwrap().condition,
            integrity::Condition::Workspace,
            "case {case}"
        );
        let moved = scene.other.join("moved");
        if moved.exists() {
            // Where it is now it goes on as before, and is not listed twice.
            let mut ws = Workspace::open(&moved).unwrap();
            let level = stream(&game, LEVEL);
            ws.set_resources(&game, "e", level, &[edit(MESH, vec![3; 90])])
                .unwrap();
            ws.apply(&game, ApplyOptions::default()).unwrap();
            assert!(ws.status(&game).unwrap().is_up_to_date());
            let ledger = Ledger::load(&scene.root).unwrap();
            assert_eq!(ledger.writers.len(), 1, "case {case}");
            assert!(ledger.writers[0].id.dir.ends_with("moved"));
        }
        restores(&scene, Op::Restore, &pristine, &format!("case {case}"));
        assert!(!scene.root.join("gf2/doctor/props.str").exists());
        ensure_workspace_not_in_game(&game).unwrap();
    }
}

/// An installation of version 1.4.2: records next to the owners, no list.
#[test]
fn records_of_an_older_version_are_taken_over() {
    for op in [Op::Workspace, Op::Mods] {
        let (scene, pristine) = Scene::new(op);
        let game = scene.game();
        if op == Op::Workspace {
            // The game's own workspace: the only one that version knew.
            let mut ws = Workspace::for_game(&game, None).unwrap();
            record_all(&mut ws, &game, "text");
            ws.apply(&game, ApplyOptions::default()).unwrap();
        } else {
            scene.run(op).unwrap();
        }
        fs::remove_file(scene.root.join(LEDGER_FILE)).unwrap();
        assert!(originals::changed(&game).unwrap().is_empty());
        match op {
            Op::Mods => assert!(ensure_mods_not_in_game(&game).is_err()),
            _ => assert!(ensure_workspace_not_in_game(&game).is_err()),
        }
        restores(&scene, op, &pristine, &format!("{op:?}"));
    }
    // A workspace in another folder gets into the list with its next write.
    let (scene, pristine) = Scene::new(Op::WorkspaceBack);
    fs::remove_file(scene.root.join(LEDGER_FILE)).unwrap();
    let game = scene.game();
    let mut ws = Workspace::open(scene.workspace()).unwrap();
    ws.apply(&game, ApplyOptions::default()).unwrap();
    assert_eq!(Ledger::load(&scene.root).unwrap().writers.len(), 1);
    restores(&scene, Op::Restore, &pristine, "listed again");

    // An older version wrote after this one: its own record is right, the
    // list is not, and nobody else is blamed for the files.
    let (scene, pristine) = Scene::new(Op::Mods);
    scene.run(Op::Mods).unwrap();
    let list = fs::read(scene.root.join(LEDGER_FILE)).unwrap();
    scene.install_built(&scene.game(), "2.0");
    scene.run(Op::ModsAgain).unwrap();
    fs::write(scene.root.join(LEDGER_FILE), list).unwrap();
    let blamed = originals::changed(&scene.game()).unwrap();
    assert!(blamed.is_empty(), "{blamed:?}");
    restores(&scene, Op::Restore, &pristine, "an older version after");

    // One that never writes again is not known: its streams and movies come
    // back from the backups, and what it created is told.
    // Those versions could not remove a resource.
    let (scene, pristine) = Scene::new(Op::WorkspaceBack);
    let mut ws = Workspace::open(scene.workspace()).unwrap();
    let removed = ws.removed();
    assert_eq!(removed.len(), 1);
    ws.revert(&removed, "Keep").unwrap();
    ws.apply(&scene.game(), ApplyOptions::default()).unwrap();
    drop(ws);
    fs::remove_file(scene.root.join(LEDGER_FILE)).unwrap();
    let report = restore_originals(&scene.game()).unwrap();
    assert_eq!(report.changed, Vec::<String>::new());
    let created = format!("{CREATED}.str");
    let told = |w: &String| w.starts_with(&created);
    assert!(report.warnings.iter().any(told), "{report:?}");
    let mut left = snapshot(&scene.root);
    assert!(left.remove(&created).is_some());
    assert_same(&left, &pristine, "unknown workspace");
}

/// A write of version 1.4.2 that was killed: an undo folder without a
/// journal and a record that says what was about to be written.
#[test]
fn an_unfinished_write_of_an_older_version_is_put_back() {
    let (scene, pristine) = Scene::new(Op::Workspace);
    let game = scene.game();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    record_all(&mut ws, &game, "text");
    crate::game::STOP_WRITE_AFTER.set(Some(4));
    assert!(ws.apply(&game, ApplyOptions::default()).is_err());
    crate::game::STOP_WRITE_AFTER.set(None);
    fs::remove_file(scene.root.join(JOURNAL_FILE)).unwrap();
    assert!(!interrupted_writes(&game).unwrap().is_empty());
    restores(&scene, Op::Restore, &pristine, "1.4.2");
}

/// What a store or a person puts into the game after a write was broken off
/// is not deleted by undoing it.
#[test]
fn undoing_leaves_what_others_put_there() {
    let (scene, _) = Scene::new(Op::ModsBack);
    crate::game::STOP_WRITE_AFTER.set(Some(100));
    assert!(scene.run(Op::ModsBack).is_ok(), "fewer steps than that");
    crate::game::STOP_WRITE_AFTER.set(None);
    let (scene, _) = Scene::new(Op::ModsBack);
    let level = scene.root.join("gf2/level.str");
    crate::game::STOP_WRITE_AFTER.set(Some(3));
    assert!(scene.run(Op::ModsBack).is_err());
    crate::game::STOP_WRITE_AFTER.set(None);
    let theirs = new_level(&fs::read(&level).unwrap());
    fs::write(&level, &theirs).unwrap();
    let lock = GameLock::acquire(&scene.root).unwrap();
    assert!(lock.notes().iter().any(|n| n.starts_with("gf2/level.str")));
    drop(lock);
    assert_eq!(fs::read(&level).unwrap(), theirs);
    // The original has its backup, and theirs is not taken for ours.
    assert!(scene.root.join(BACKUP_DIR).join("gf2/level.str").is_file());
    assert_eq!(
        originals::changed(&scene.game()).unwrap(),
        ["gf2/level.str"]
    );
}

/// The disk is full when the write is undone: no space is needed for it.
#[test]
fn a_full_disk_does_not_stop_undoing() {
    let (scene, _) = Scene::new(Op::ModsAgain);
    let before = (snapshot(&scene.root), scene.records());
    crate::game::STOP_WRITE_AFTER.set(Some(3));
    assert!(scene.run(Op::ModsAgain).is_err());
    crate::game::STOP_WRITE_AFTER.set(None);
    crate::atomic::FULL_DISK.set(true);
    let result = GameLock::acquire(&scene.root);
    crate::atomic::FULL_DISK.set(false);
    result.unwrap();
    whole(&scene, &before, &before.0, true, "full disk");
}

/// A game installed again in another version: its files are not replaced by
/// the old backups, neither by restoring nor by writing, and can be taken
/// as the originals.
#[test]
fn a_new_version_of_the_game_is_not_overwritten() {
    let (scene, pristine) = Scene::new(Op::Accept);
    let game = scene.game();
    let new = new_level(&pristine["gf2/level.str"]);
    let read = |rel: &str| fs::read(scene.root.join(rel)).unwrap();
    assert_eq!(originals::changed(&game).unwrap(), ["gf2/level.str"]);
    let mut ws = Workspace::open(scene.workspace()).unwrap();
    let error = ws.apply(&game, ApplyOptions::default()).unwrap_err();
    assert!(error.to_string().contains("--accept-changed"), "{error}");
    let report = restore_originals(&game).unwrap();
    assert_eq!(report.changed, ["gf2/level.str"]);
    assert_eq!(read("gf2/level.str"), new);
    // Still offered: restoring once does not decide it.
    assert_eq!(originals::changed(&game).unwrap(), ["gf2/level.str"]);
    let accepted = originals::accept(&game).unwrap();
    assert_eq!(accepted.accepted, ["gf2/level.str"]);
    let kept = scene.root.join(accepted.kept_in.unwrap());
    let kept = fs::read(kept.join("gf2/level.str")).unwrap();
    assert_eq!(kept, pristine["gf2/level.str"], "the old one is kept");
    assert!(originals::changed(&game).unwrap().is_empty());
    // The changes go onto the new files, and those come back.
    ws.apply(&game, ApplyOptions::default()).unwrap();
    assert!(ws.status(&game).unwrap().is_up_to_date());
    assert_ne!(read("gf2/level.str"), new);
    let backup = scene.root.join(BACKUP_DIR).join("gf2/level.str");
    assert_eq!(fs::read(backup).unwrap(), new);
    restore_originals(&game).unwrap();
    assert_eq!(read("gf2/level.str"), new);

    // Or the person says that the backups are right.
    let (scene, pristine) = Scene::new(Op::Accept);
    let options = RestoreOptions {
        replace_changed: true,
    };
    let report = restore_with(&scene.game(), options).unwrap();
    assert!(report.changed.is_empty());
    assert_same(&snapshot(&scene.root), &pristine, "replaced");
    let aside = scene.root.join(SET_ASIDE_DIR).join("gf2/level.str");
    assert_eq!(fs::read(aside).unwrap(), new);
}

/// Code a mod cannot do without comes with the data or not at all (R10);
/// code it can do without does not hold the data up.
#[test]
fn data_and_required_code_are_one_write() {
    let (scene, pristine) = Scene::new(Op::Mods);
    // The last steps of the write are the files of the code.
    for step in 0.. {
        crate::game::FAIL_WRITE_AFTER.set(Some(step));
        let result = scene.run(Op::Mods);
        crate::game::FAIL_WRITE_AFTER.set(None);
        if result.is_ok() {
            assert!(step >= 10, "{step}");
            break;
        }
        assert_same(&snapshot(&scene.root), &pristine, &format!("step {step}"));
    }
    let game = scene.game();
    let mods = scene.mods(&game);
    assert_eq!(native::tests::state(&mods, "all"), NativeState::Installed);
    assert!(scene.root.join("scripts/a.asi").is_file());
}

/// A first installation that was killed: its folder is known by its mark
/// and goes with the next change of the mods; nothing else in that place is
/// touched.
#[test]
fn a_first_installation_killed_at_any_step_can_be_repeated() {
    let mut seen_leftover = false;
    for n in 1.. {
        let (scene, _) = Scene::new(Op::Workspace);
        native::tests::host(&scene.other);
        let game = scene.game();
        let dir = scene.other.join("m");
        let mut ws = Workspace::create(dir.join("ws"), &game).unwrap();
        record_all(&mut ws, &game, "text");
        let package = scene.other.join("m.zip");
        build_from_workspace(&ws, &plain("m"), None, None, &package).unwrap();
        let code = scene.child(Op::Install, n, None).wait().unwrap().code();
        let mut mods = scene.mods(&game);
        let place = mods.dir().join("m");
        let leftover = place.exists() && mods.get("m").is_none();
        seen_leftover |= leftover;
        // Any change of the mods clears it away.
        if leftover && n % 2 == 0 {
            mods.changing(|_| Ok(())).unwrap();
            assert!(!place.exists(), "killed at {n}");
        }
        mods.install_file(&game, &package, true)
            .unwrap_or_else(|e| panic!("killed at {n}: {e}"));
        assert!(mods.get("m").unwrap().problem.is_none());
        let hidden = |dir: &Path| {
            let names = fs::read_dir(dir).unwrap();
            let names = names.map(|e| e.unwrap().file_name().into_string().unwrap());
            names.filter(|n| n.starts_with('.')).collect::<Vec<_>>()
        };
        let mut left = hidden(mods.dir());
        left.retain(|name| !name.ends_with(crate::atomic::TEMP_SUFFIX));
        assert_eq!(left, Vec::<String>::new(), "killed at {n}");
        assert_eq!(hidden(&place), Vec::<String>::new(), "killed at {n}");
        if code == Some(0) {
            break;
        }
    }
    assert!(seen_leftover);
}

/// The folder a version without the mark left: the same mod installs over
/// it, a folder with anything else in it stays.
#[test]
fn an_unmarked_folder_goes_only_when_it_is_the_same_mod() {
    let (scene, _) = Scene::new(Op::Workspace);
    let game = scene.game();
    let mut ws = Workspace::open(scene.workspace()).unwrap();
    record_all(&mut ws, &game, "text");
    let package = scene.other.join("m.zip");
    build_from_workspace(&ws, &plain("m"), None, None, &package).unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &package, true).unwrap();
    let registry = mods.dir().join("registry.json");
    let forget = || {
        fs::remove_file(&registry).unwrap();
        ModManager::open(&game).unwrap()
    };
    let mut mods = forget();
    mods.install_file(&game, &package, true).unwrap();
    let mut mods = forget();
    let notes = mods.dir().join("m/notes.txt");
    fs::write(&notes, "mine").unwrap();
    assert!(mods.install_file(&game, &package, true).is_err());
    assert_eq!(fs::read(&notes).unwrap(), b"mine");
}
