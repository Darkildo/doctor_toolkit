//! Texts of scripts kept with a workspace, a project and a mod; new scripts
//! written as text.

use super::deploy::{self, create_from_text};
use super::deploy_tests::script_game;
use super::graph::StartSettings;
use super::source::{self, Origin};
use super::trial::{self, TrialSource};
use crate::game::GameInstance;
use crate::import::file::FileTarget;
use crate::mods::{self, ModArchive, ModInfo};
use crate::resource::lua;
use crate::workspace::{self, Source, Workspace};

const TEXT: &str = "-- what it is for\nlocal greeting = 'hi' -- said once\nprint(greeting)\n";

fn on_load() -> StartSettings {
    StartSettings {
        on_load: true,
        ..StartSettings::default()
    }
}

/// A workspace with the script `hello` made from [`TEXT`].
fn with_script() -> (tempfile::TempDir, GameInstance, Workspace, FileTarget) {
    let (dir, game) = script_game();
    let index = game.build_index(|_| {}).0;
    let zone = game.find_stream("gf2/zone").unwrap();
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let made = create_from_text(&game, &index, &mut ws, zone, "hello", &on_load(), TEXT).unwrap();
    assert!(made.changed && !made.updated);
    let target = FileTarget::Added(made.key);
    (dir, game, ws, target)
}

fn shown(game: &GameInstance, ws: &Workspace, target: &FileTarget) -> source::ScriptText {
    let data = target.current(game, ws).unwrap();
    source::text(Some(ws), target.key(), &data).unwrap()
}

#[test]
fn a_new_script_is_one_operation_with_its_text_and_object() {
    let (_dir, game, mut ws, target) = with_script();
    assert_eq!(ws.head(), 1);
    let text = shown(&game, &ws, &target);
    assert_eq!((text.text.as_str(), &text.origin), (TEXT, &Origin::Kept));
    let zone = game.find_stream("gf2/zone").unwrap();
    let found = deploy::find(&game, &ws, zone, "hello.lua")
        .unwrap()
        .unwrap();
    assert_eq!(found.objects.len(), 1);
    assert!(found.start.unwrap().on_load);
    // The name is taken; a bad text and a bad name record nothing.
    let index = game.build_index(|_| {}).0;
    let mut again = |name: &str, text: &str| {
        create_from_text(&game, &index, &mut ws, zone, name, &on_load(), text)
            .unwrap_err()
            .to_string()
    };
    assert!(again("hello", TEXT).contains("already"));
    assert!(again("other", "x = 1\ny = = 2").contains("line 2"));
    assert!(again("a b", TEXT).contains("cannot name"));
    assert_eq!(ws.head(), 1);
    ws.undo().unwrap();
    assert!(ws.is_empty() && ws.sources().next().is_none());
    ws.redo().unwrap();
    assert_eq!(shown(&game, &ws, &target).text, TEXT);
    // Taking the script out takes its text.
    assert!(deploy::remove(&game, &mut ws, zone, "hello.lua").unwrap());
    assert!(ws.sources().next().is_none());
    ws.undo().unwrap();
    assert_eq!(shown(&game, &ws, &target).text, TEXT);
}

#[test]
fn comments_alone_are_an_edit_that_can_be_undone() {
    let (_dir, game, mut ws, target) = with_script();
    let commented = TEXT.replace("said once", "said twice");
    let before = target.current(&game, &ws).unwrap();
    let saved = source::save(&game, &mut ws, &target, commented.as_bytes(), "Edit").unwrap();
    assert!(saved.changed && saved.kept);
    assert_eq!(target.current(&game, &ws).unwrap(), before);
    assert_eq!(shown(&game, &ws, &target).text, commented);
    assert!(
        !source::save(&game, &mut ws, &target, commented.as_bytes(), "Edit")
            .unwrap()
            .changed
    );
    let mut ws = Workspace::open(ws.dir()).unwrap();
    assert_eq!(shown(&game, &ws, &target).text, commented);
    ws.undo().unwrap();
    assert_eq!(shown(&game, &ws, &target).text, TEXT);
}

/// Bytecode that came from elsewhere is shown, not the text that is not it.
#[test]
fn a_text_never_stands_for_other_bytecode() {
    let (_dir, game, mut ws, target) = with_script();
    let other = lua::compile_for_game(b"print('from elsewhere')", b"hello.lua").unwrap();
    target
        .record(&game, &mut ws, other, "Import hello.luac")
        .unwrap();
    let text = shown(&game, &ws, &target);
    assert!(text.text.contains("from elsewhere"));
    assert_eq!(text.of_other.as_deref(), Some(TEXT));
    assert!(text.note().is_some());
    // The next text put there is the script again; undo goes all the way back.
    source::save(&game, &mut ws, &target, b"x = 1", "Edit").unwrap();
    assert_eq!(shown(&game, &ws, &target).origin, Origin::Kept);
    ws.undo().unwrap();
    ws.undo().unwrap();
    assert_eq!(shown(&game, &ws, &target).text, TEXT);
}

#[test]
fn a_text_that_is_not_utf8_is_told() {
    let (_dir, game, mut ws, target) = with_script();
    let saved = source::save(&game, &mut ws, &target, b"s = '\xE9'", "Edit").unwrap();
    assert!(saved.changed && !saved.kept);
    assert!(saved.notes()[1].contains("not UTF-8"));
    let text = shown(&game, &ws, &target);
    assert!(matches!(text.origin, Origin::Decompiled(_)));
}

/// A program that does not know the texts must not open the workspace and
/// drop them; one without texts is written as before.
#[test]
fn only_a_workspace_with_texts_has_the_new_version() {
    let (_dir, _game, mut ws, _) = with_script();
    assert_eq!(ws.manifest().version, workspace::SOURCES_VERSION);
    ws.undo().unwrap();
    // Redo would bring the text back.
    assert_eq!(ws.manifest().version, workspace::SOURCES_VERSION);
    let (dir, game) = script_game();
    let index = game.build_index(|_| {}).0;
    let zone = game.find_stream("gf2/zone").unwrap();
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let chunk = lua::compile_for_game(TEXT.as_bytes(), b"hello.lua").unwrap();
    let script = deploy::Script {
        chunk_name: "hello.lua",
        start: &on_load(),
        chunk: &chunk,
        text: None,
    };
    deploy::deploy_script(&game, &index, &mut ws, zone, &script).unwrap();
    assert_eq!(ws.manifest().version, workspace::VERSION);
    let json = std::fs::read_to_string(ws.dir().join("manifest.json")).unwrap();
    assert!(!json.contains("\"sources\""), "{json}");
}

/// The payload of a text is kept as long as an operation needs it.
#[test]
fn texts_outlive_garbage_collection() {
    let (_dir, game, mut ws, target) = with_script();
    source::save(&game, &mut ws, &target, b"x = 2 -- two", "Edit").unwrap();
    ws.collect_garbage().unwrap();
    ws.undo().unwrap();
    ws.collect_garbage().unwrap();
    assert_eq!(shown(&game, &ws, &target).text, TEXT);
    ws.redo().unwrap();
    assert_eq!(shown(&game, &ws, &target).text, "x = 2 -- two");
    let since = ws.head() - 1;
    source::save(&game, &mut ws, &target, b"x = 3 -- three", "Edit").unwrap();
    ws.squash(since, "Both").unwrap();
    assert_eq!(shown(&game, &ws, &target).text, "x = 3 -- three");
    ws.undo().unwrap();
    assert_eq!(shown(&game, &ws, &target).text, TEXT);
    ws.redo().unwrap();
    assert!(
        ws.forget_sources(&[target.key().clone()], "Forget")
            .unwrap()
    );
    let data = target.current(&game, &ws).unwrap();
    assert_eq!(ws.source_for(target.key(), &data).unwrap(), Source::None);
}

#[test]
fn a_mod_has_the_text_only_when_asked() {
    let (dir, _game, ws, target) = with_script();
    let build = |texts: bool| {
        let out = dir.path().join(format!("mod-{texts}.zip"));
        let info = ModInfo {
            id: "hello".into(),
            name: "Hello".into(),
            version: "1.0.0".into(),
            script_texts: texts,
            ..ModInfo::default()
        };
        let report = mods::build_from_workspace(&ws, &info, None, None, &out).unwrap();
        (ModArchive::open(&out).unwrap(), report)
    };
    let (plain, _) = build(false);
    assert!(plain.manifest().script_texts.is_empty());
    let bytes = std::fs::read(dir.path().join("mod-false.zip")).unwrap();
    assert!(!bytes.windows(8).any(|w| w == b"scripts/"));
    let (mut with, report) = build(true);
    assert!(
        report.notes.iter().all(|n| !n.contains("no text")),
        "{:?}",
        report.notes
    );
    assert_eq!(with.warnings(), [""; 0]);
    with.verify().unwrap();
    let text = with.manifest().script_texts[0].clone();
    assert_eq!(text.key, *target.key());
    assert!(
        text.file.starts_with("scripts/gf2/zone/hello_"),
        "{}",
        text.file
    );
    assert_eq!(with.read_text(&text).unwrap().unwrap(), TEXT.as_bytes());
    // The format is the one the mod had without it.
    assert_eq!(
        with.manifest().format_version,
        plain.manifest().format_version
    );
}

#[test]
fn an_installed_mod_is_exported_with_its_texts() {
    let (dir, game, ws, _) = with_script();
    let info = ModInfo {
        id: "hello".into(),
        name: "Hello".into(),
        version: "1.0.0".into(),
        script_texts: true,
        ..ModInfo::default()
    };
    let mut manager = mods::ModManager::open(&game).unwrap();
    manager.install_workspace(&game, &ws, &info, None).unwrap();
    let out = dir.path().join("out.zip");
    manager.export("hello", &out).unwrap();
    let mut archive = ModArchive::open(&out).unwrap();
    archive.verify().unwrap();
    let text = archive.manifest().script_texts[0].clone();
    assert_eq!(archive.read_text(&text).unwrap().unwrap(), TEXT.as_bytes());
    // Installed by a program that did not keep the texts.
    let hash = &text.text.sha256;
    let mut found = Vec::new();
    let mut folders = vec![game.root().join("_doctor_toolkit")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path
                .to_string_lossy()
                .replace(['/', '\\'], "")
                .contains(hash.as_str())
            {
                found.push(path);
            }
        }
    }
    assert!(!found.is_empty());
    for path in found {
        std::fs::remove_file(path).unwrap();
    }
    manager.export("hello", &out).unwrap();
    let archive = ModArchive::open(&out).unwrap();
    assert!(archive.manifest().script_texts.is_empty());
}

#[test]
fn a_trial_run_ends_and_names_the_line() {
    let run = |text: &str, steps: &[&str]| {
        let steps: Vec<String> = steps.iter().map(|s| (*s).to_owned()).collect();
        let source = TrialSource::Lua {
            source: text.as_bytes().to_vec(),
            name: "t.lua".into(),
        };
        trial::run(&source, &steps, None).unwrap()
    };
    let r = run("local x\n\nx.y = 1", &[]);
    assert_eq!(r.line, Some(3), "{:?}", r.error);
    let r = run(
        "x = 1\nlocal function f()\n  while true do end\nend\nf()",
        &[],
    );
    assert_eq!(r.line, Some(3), "{:?}", r.error);
    assert!(r.error.unwrap().contains("instruction limit"));
    let r = run("t = {}\nwhile true do t = {t} end", &[]);
    assert_eq!(r.line, Some(2), "{:?}", r.error);
    assert!(r.error.unwrap().contains("not enough memory"));
    // The error of a function with a bad text of its own.
    let bad = TrialSource::Lua {
        source: b"x = 1\ny = = 2".to_vec(),
        name: "t.lua".into(),
    };
    let e = trial::run(&bad, &[], None).unwrap_err().to_string();
    assert_eq!(trial::error_line("t.lua", &e), Some(2), "{e}");
    // The script a new one starts from runs as it is.
    let source = TrialSource::Lua {
        source: source::template("fresh").into_bytes(),
        name: "fresh.lua".into(),
    };
    let r = trial::run(&source, &["send:x".into(), "stop".into()], None).unwrap();
    assert_eq!(r.error, None);
}

#[test]
fn the_time_of_a_script_is_limited() {
    let chunk = lua::compile(b"while true do end", b"t.lua", 4).unwrap();
    let mut vm = lua::vm::Vm::new();
    vm.step_limit = u64::MAX;
    vm.limit_time(std::time::Duration::from_millis(50));
    let e = vm.run_chunk(&chunk).unwrap_err();
    assert!(e.fatal && e.text().contains("time limit"), "{e}");
}

/// A script by its name: made the first time, edited after that, those of
/// the game included; what the game does not have is told with its line.
#[test]
fn writing_a_script_makes_it_or_edits_it() {
    let (dir, game) = script_game();
    let index = game.build_index(|_| {}).0;
    let zone = game.find_stream("gf2/zone").unwrap();
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let write = |ws: &mut Workspace, name: &str, start: Option<&StartSettings>, text: &str| {
        let writing = source::Writing {
            stream: zone,
            name,
            start,
            text: text.as_bytes(),
        };
        source::write(&game, &index, ws, &writing)
    };
    let made = write(&mut ws, "hello.lua", None, "x = 1\nPlayEmxx(x)").unwrap();
    assert!(made.created && made.changed);
    assert_eq!((made.unknown.len(), made.unknown[0].line), (1, 2));
    let again = write(&mut ws, "HELLO", None, "x = 1\nPlayEmxx(x)\nNoSuch()").unwrap();
    assert!(!again.created && again.changed && again.key == made.key);
    // Only what is new.
    assert_eq!(again.unknown[0].name, "NoSuch");
    let on_message = StartSettings {
        message: Some("go".into()),
        ..StartSettings::default()
    };
    write(&mut ws, "hello", Some(&on_message), "x = 2 -- two").unwrap();
    let found = deploy::find(&game, &ws, zone, "hello.lua")
        .unwrap()
        .unwrap();
    assert_eq!(found.start, Some(on_message));
    assert_eq!(ws.head(), 3);
    assert!(write(&mut ws, "hello", None, "x = = 2").is_err());
    assert_eq!(ws.head(), 3);
}

/// The file of a project is the author's text, in both directions, and a
/// change of its comments alone is not lost.
#[test]
fn a_project_builds_and_pulls_the_authors_text() {
    use crate::project::{self, BuildOptions, NewProject, Project};
    let (dir, game, mut ws, target) = with_script();
    let new = NewProject {
        from_workspace: true,
        ..NewProject::default()
    };
    let root = dir.path().join("project");
    let ws_dir = ws.dir().to_owned();
    let (project, _) = project::create_from(&game, &ws, None, &root, &new, Some(ws_dir)).unwrap();
    let id = project
        .entries()
        .map(|(id, ..)| id)
        .find(|id| id.ends_with(".lua"))
        .expect("the script has a file");
    let file = root.join(&id);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), TEXT);
    let unchanged = |ws: &Workspace| Project::open(&root).unwrap().status(ws).unwrap().to_build();
    assert_eq!(unchanged(&ws), 0);

    // From the file: a comment.
    let commented = TEXT.replace("said once", "said twice");
    std::fs::write(&file, &commented).unwrap();
    assert_eq!(unchanged(&ws), 1);
    let project = Project::open(&root).unwrap();
    project
        .build(&game, &mut ws, &BuildOptions::default())
        .unwrap();
    assert_eq!(shown(&game, &ws, &target).text, commented);
    assert_eq!(unchanged(&ws), 0);

    // From the workspace: a comment again, and nothing but a comment.
    let more = commented + "-- the end\n";
    source::save(&game, &mut ws, &target, more.as_bytes(), "Edit").unwrap();
    let mut project = Project::open(&root).unwrap();
    assert_eq!(
        project.pull(&game, &ws, &[]).unwrap(),
        std::slice::from_ref(&id)
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), more);

    // The mod of the project has the text when the project says so.
    assert!(!project.mod_info().script_texts);
    project.config.build.script_texts = true;
    assert!(project.mod_info().script_texts);
}
