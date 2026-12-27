//! The report on the miniature game: a good mod, each kind of problem, the
//! copy of the game and its return.

use std::path::Path;

use super::*;
use crate::mods::fold::tests::{add_crate, edit_group, edit_table, guid, info, town, workspace};
use crate::mods::manager::ModApplyOptions;
use crate::resource::dlg::tests::with_choice;
use crate::resource::simgroup::Value;
use crate::testing::{self, LEVEL, STRINGS, YARD, YARD_SIMGROUP};
use crate::workspace::tests::{game_data, new_resource, snapshot, stream};
use crate::workspace::{ApplyOptions, FileKey};

const VARIABLE_SWITCH: u32 = 0x5555_e170;

fn params(dir: &Path) -> Params {
    Params {
        dir: Some(dir.to_path_buf()),
        ..Params::default()
    }
}

fn good_info(id: &str) -> ModInfo {
    ModInfo {
        author: "me".into(),
        description: "More crates in the yard.".into(),
        ..info(id, "1.0.0")
    }
}

fn run(game: &GameInstance, source: Source<'_>) -> Report {
    let work = tempfile::tempdir().unwrap();
    let report = check(game, source, &params(work.path()), &mut |_| {}).unwrap();
    let left: Vec<_> = std::fs::read_dir(work.path()).unwrap().collect();
    assert!(left.is_empty(), "the copy is removed: {left:?}");
    report
}

fn of_workspace(game: &GameInstance, ws: &Workspace, info: &ModInfo) -> Report {
    run(
        game,
        Source::Workspace {
            ws,
            info,
            keys: None,
        },
    )
}

fn found(report: &Report, code: Code) -> Vec<&Issue> {
    report.issues.iter().filter(|i| i.code == code).collect()
}

fn table(game: &GameInstance, dir: &Path, text: &str) -> Workspace {
    workspace(game, dir, LEVEL, STRINGS, |data| {
        edit_table(data, |t| t.strings[0][0] = text.to_owned())
    })
}

#[test]
fn a_good_mod_is_installed_read_and_removed() {
    let (dir, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let before = snapshot(dir.path());
    let ws = workspace(
        &game,
        &temp.path().join("ws"),
        YARD,
        YARD_SIMGROUP,
        |data| edit_group(data, |g| add_crate(g, 40)),
    );
    let info = good_info("crates");
    let report = of_workspace(&game, &ws, &info);
    assert!(report.ok, "{report:#?}");
    assert_eq!(report.warnings, 0, "{report:#?}");
    let trial = report.trial.clone().unwrap();
    assert!(trial.restored);
    assert_eq!(trial.resources_read, 1);
    assert!(trial.files_written >= 1 && trial.files_compared > 2);
    assert_eq!(found(&report, Code::NoPreview).len(), 1);
    assert_eq!(snapshot(dir.path()), before, "the game is not written");
    assert!(!dir.path().join("_doctor_toolkit").exists());

    // The finished file says the same.
    let zip = temp.path().join("crates.zip");
    crate::mods::build_from_workspace(&ws, &info, None, None, &zip).unwrap();
    let of_file = run(&game, Source::Package(&zip));
    assert_eq!(of_file.issues, report.issues);
    assert_eq!(of_file.trial, report.trial);
    let json = serde_json::to_value(&of_file).unwrap();
    assert_eq!(json["ok"], true);
    assert_eq!(json["mod"]["id"], "crates");
    assert_eq!(json["issues"][0]["code"], "no_preview");
}

/// What a workspace in another folder has in the game is put back in the copy
/// only: its own record and the game stay.
#[test]
fn a_workspace_elsewhere_is_left_alone() {
    let (dir, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let mut other = table(&game, &temp.path().join("other"), "Other");
    other.apply(&game, ApplyOptions::default()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let before = (snapshot(dir.path()), snapshot(&temp.path().join("other")));

    let zip = temp.path().join("crates.zip");
    let (_original_dir, original) = town();
    let ws = workspace(
        &original,
        &temp.path().join("ws"),
        YARD,
        YARD_SIMGROUP,
        |data| edit_group(data, |g| add_crate(g, 40)),
    );
    crate::mods::build_from_workspace(&ws, &good_info("crates"), None, None, &zip).unwrap();
    let report = run(&game, Source::Package(&zip));
    assert!(report.ok, "{report:#?}");
    assert_eq!(found(&report, Code::NotTried).len(), 0, "{report:#?}");
    assert!(report.trial.unwrap().restored);
    let after = (snapshot(dir.path()), snapshot(&temp.path().join("other")));
    assert_eq!(after, before);
}

/// A resource the mod removes is gone from the copy and comes back: no error.
#[test]
fn a_mod_that_removes_a_resource_is_tried() {
    let (dir, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let before = snapshot(dir.path());
    let mut ws = Workspace::create(temp.path().join("ws"), &game).unwrap();
    let at = stream(&game, LEVEL);
    let file = game.open_stream(at).unwrap();
    let key = ResourceKey::new(LEVEL, &file.layout().resources[STRINGS].header);
    ws.remove_resources(&game, "remove", std::slice::from_ref(&key))
        .unwrap();
    let report = of_workspace(&game, &ws, &good_info("fewer"));
    assert!(report.ok, "{report:#?}");
    let trial = report.trial.unwrap();
    assert!(trial.restored);
    assert_eq!(trial.resources_read, 1);
    assert_eq!(snapshot(dir.path()), before, "the game is not written");
}

/// A mod with a sound the game does not have (a new voice line): its content
/// is checked like any other.
#[test]
fn a_mod_with_a_new_sound_is_checked() {
    use crate::workspace::tests::fake_game_with_files;
    let (_dir, game) = fake_game_with_files();
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(temp.path().join("ws"), &game).unwrap();
    let key = FileKey::archive_entry("audiostreams\\c1_xxx_0\\d_doc1_xxx_0000001.exa.snu");
    ws.change_resources_and_new_files(&game, "New line", &[], vec![(key, vec![7; 4000])])
        .unwrap();
    let report = of_workspace(&game, &ws, &good_info("voice"));
    assert_eq!(found(&report, Code::NotTried).len(), 0, "{report:#?}");
    assert!(report.trial.unwrap().restored);
}

#[test]
fn a_damaged_file_and_an_empty_description() {
    let (_dir, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let zip = temp.path().join("bad.zip");
    std::fs::write(&zip, b"PK nothing").unwrap();
    let report = run(&game, Source::Package(&zip));
    assert!(!report.ok);
    assert_eq!(report.issues[0].code, Code::BadFile);

    let ws = table(&game, &temp.path().join("ws"), "Hi");
    let plain = ModInfo {
        name: "My mod".into(),
        ..info("plain", "1")
    };
    let report = of_workspace(&game, &ws, &plain);
    assert!(report.ok, "{report:#?}");
    for code in [Code::NoName, Code::NoAuthor, Code::NoDescription] {
        assert_eq!(found(&report, code).len(), 1, "{code:?}: {report:#?}");
    }
}

/// Another mod the changes stand on: an error when it is not named, tried
/// with it when it is.
#[test]
fn a_mod_it_needs_has_to_be_named() {
    let (dir, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let first = table(&game, &temp.path().join("first"), "First");
    let mut manager = ModManager::open(&game).unwrap();
    manager
        .install_workspace(&game, &first, &good_info("first"), None)
        .unwrap();
    manager.apply(&game, ModApplyOptions::default()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let before = snapshot(dir.path());

    let mut second = Workspace::create(temp.path().join("second"), &game).unwrap();
    let at = stream(&game, LEVEL);
    let data = second.current_data(&game, at, STRINGS).unwrap();
    let data = edit_table(&data, |t| t.strings[0][1] = "Second".into());
    second
        .set_resources(
            &game,
            "edit",
            at,
            &[crate::workspace::tests::edit(STRINGS, data)],
        )
        .unwrap();
    let mut info = good_info("second");
    let report = of_workspace(&game, &second, &info);
    assert!(!report.ok);
    let issue = found(&report, Code::MissingDependency)[0];
    assert_eq!(issue.place, Place::Dependency { id: "first".into() });

    crate::mods::add_suggested_dependencies(&mut info, &game, &second, None).unwrap();
    let report = of_workspace(&game, &second, &info);
    assert!(report.ok, "{report:#?}");
    let trial = report.trial.unwrap();
    assert_eq!(trial.with, ["first"]);
    assert!(trial.restored);
    assert_eq!(snapshot(dir.path()), before);

    // Without the other mod here it cannot be tried, which is said.
    let zip = temp.path().join("second.zip");
    crate::mods::build_from_workspace(&second, &info, None, None, &zip).unwrap();
    let (_clean, game) = town();
    let report = run(&game, Source::Package(&zip));
    assert_eq!(found(&report, Code::DependencyNotHere).len(), 1);
    assert!(report.trial.is_none());
}

#[test]
fn names_that_lead_nowhere() {
    let (_dir, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let schema = crate::logic_graph::LogicSchema::gf2();
    // A class with an attribute that names an object.
    let of_ref = crate::game_types::attr_types()
        .iter()
        .find(|t| matches!(t.2.ty, crate::game_types::SemanticType::Ref(_)))
        .map(|t| (t.0, t.1))
        .unwrap();
    assert!(schema.semantic(of_ref.0, of_ref.1).is_some());
    let mut ws = workspace(
        &game,
        &temp.path().join("ws"),
        YARD,
        YARD_SIMGROUP,
        |data| {
            edit_group(data, |g| {
                let switch = g
                    .push_object(VARIABLE_SWITCH, guid(50), &[(VARIABLE_SWITCH, 8)])
                    .unwrap();
                let hash = crate::resource::simgroup::Hash32(0x1234_5678);
                g.set_class_attr(switch, VARIABLE_SWITCH, 1, Some(Value::Hash(hash)))
                    .unwrap();
                let building = crate::hash::sdbm(b"building");
                let venue = g.push_object(building, guid(52), &[(building, 6)]).unwrap();
                g.set_class_attr(venue, building, 5, Some(Value::Guid(guid(98))))
                    .unwrap();
                let namer = g
                    .push_object(of_ref.0, guid(51), &[(of_ref.0, of_ref.1 + 1)])
                    .unwrap();
                g.set_class_attr(namer, of_ref.0, of_ref.1, Some(Value::Guid(guid(99))))
                    .unwrap();
            })
        },
    );
    // A material with a texture of nobody, an empty text, a dialogue that
    // cannot be left.
    let material = testing::material("new_material", 0x00de_ad00);
    let mut d = with_choice();
    let choice = d.nodes.len() - 1;
    // (A branch to the node itself reads as no branch.)
    d.nodes[choice].children = vec![Some(0), Some(0), None, None, None];
    d.nodes[0].children = vec![Some(choice), Some(choice)];
    ws.add_resources(
        &game,
        "new",
        &[
            new_resource(LEVEL, b"material", 0xa77, &material),
            new_resource(LEVEL, b"dlg", 0xa78, &d.to_bytes().unwrap()),
        ],
    )
    .unwrap();
    let words = edit_table(&game_data(&game, LEVEL, STRINGS), |t| {
        t.strings[0][0] = " ".into()
    });
    ws.set_resources(
        &game,
        "text",
        stream(&game, LEVEL),
        &[crate::workspace::tests::edit(STRINGS, words)],
    )
    .unwrap();
    let report = of_workspace(&game, &ws, &good_info("nowhere"));
    for (code, level) in [
        (Code::UndeclaredVariable, Level::Error),
        (Code::MissingObject, Level::Error),
        (Code::MissingTexture, Level::Error),
        (Code::DialogueNoExit, Level::Error),
        (Code::DialogueNoText, Level::Warning),
        (Code::EmptyText, Level::Warning),
    ] {
        let list = found(&report, code);
        assert!(
            !list.is_empty() && list.iter().all(|i| i.level == level),
            "{code:?}: {report:#?}"
        );
        assert!(list[0].key().is_some(), "{list:?}");
    }
    assert!(
        found(&report, Code::MissingObject)
            .iter()
            .any(|issue| issue.what.contains("Building.5 (Don's View marker"))
    );
    // Said once, not by two checks.
    assert_eq!(found(&report, Code::DialogueNoExit).len(), 1, "{report:#?}");
    // The installation itself is fine.
    assert!(report.trial.unwrap().restored);
}

#[test]
fn a_dialogue_is_left_by_an_end_or_an_open_branch() {
    use crate::dialogue::check::{Facts, check};
    let never_ends = |d: &_| {
        let found = check(d, Facts::default());
        found.iter().any(|i| i.text.contains("never ends"))
    };
    let d = with_choice();
    assert!(!never_ends(&d));
    let mut stuck = d.clone();
    let choice = stuck.nodes.len() - 1;
    stuck.nodes[choice].children = vec![Some(0), Some(1), None, None, None];
    for n in &mut stuck.nodes[..choice] {
        for c in n.children.iter_mut().filter(|c| **c == Some(5)) {
            *c = Some(0);
        }
    }
    assert!(never_ends(&stuck));
}

#[test]
fn a_project_that_was_not_built() {
    let (dir, game) = town();
    let root = dir.path().join("../").canonicalize().unwrap();
    let place = tempfile::tempdir_in(root).unwrap();
    let ws = Workspace::for_game(&game, None).unwrap();
    let selection = crate::navigation::unpack::select(&game, &[], &[]).unwrap();
    let options = crate::project::CreateOptions {
        name: "Test Mod".into(),
        id: None,
        author: "me".into(),
        selection,
        settings: Default::default(),
    };
    let (project, _) = crate::project::create(
        &game,
        &ws,
        None,
        &place.path().join("project"),
        &options,
        &|_, _| {},
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    // A string table of the sources.
    let (id, file) = project
        .entries()
        .find(|(_, e, _)| e.type_tag == "lh2")
        .map(|(id, e, dir)| (id, project.root().join(dir).join(&e.files[0])))
        .unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let changed = text.replacen("Hello", "Good day", 1);
    assert_ne!(text, changed);
    std::fs::write(&file, changed).unwrap();
    let source = Source::Project {
        project: &project,
        ws: &ws,
    };
    let report = run(&game, source);
    let issue = found(&report, Code::UnbuiltSource)[0];
    assert_eq!(issue.place, Place::Source { entry: id });
    assert!(!report.ok);
    std::fs::remove_file(&file).unwrap();
    let report = run(&game, source);
    assert_eq!(found(&report, Code::MissingSource).len(), 1);
}

#[test]
fn what_stays_in_the_copy_is_told() {
    let (dir, _game) = town();
    let temp = tempfile::tempdir().unwrap();
    let list = trial::compare_for_tests(dir.path(), temp.path());
    assert_eq!(
        list,
        [
            ("gf2/left.str".to_owned(), "left in the game folder"),
            ("gf2/level.str".to_owned(), "other bytes than before"),
            ("gf2/level.toc".to_owned(), "gone"),
            (
                "gf2/town.str".to_owned(),
                "the file of the game itself was changed"
            ),
        ]
    );
}

#[test]
fn codes_have_names_and_words() {
    let mut names = std::collections::BTreeSet::new();
    for code in Code::ALL {
        assert!(names.insert(code.name()), "{}", code.name());
        for text in [code.harm(), code.fix()] {
            assert!(text.ends_with('.') && text.len() > 15, "{text}");
        }
    }
}
