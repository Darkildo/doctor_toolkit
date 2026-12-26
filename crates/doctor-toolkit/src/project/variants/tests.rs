//! Variants of a project's mod on the miniature game, from the project to
//! the game files: made, built, installed, chosen and changed.

use std::path::{Path, PathBuf};

use super::*;
use crate::mods::fold::tests::{add_crate, edit_group, edit_table, object, set_text, town};
use crate::mods::manager::ModApplyOptions;
use crate::mods::variants::parse_choice;
use crate::mods::{ModManager, VARIANTS_VERSION};
use crate::project::{NewDocument, PROJECT_FILE, create_document};
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::SimGroup;
use crate::testing::{LEVEL, STRINGS, YARD, YARD_SIMGROUP};
use crate::workspace::tests::{edit, game_data, key, stream};

struct World {
    dir: tempfile::TempDir,
    _game: tempfile::TempDir,
    root: PathBuf,
}

fn variant(id: &str, name: &str) -> VariantConfig {
    VariantConfig {
        id: id.into(),
        name: name.into(),
        ..Default::default()
    }
}

fn groups() -> Vec<GroupConfig> {
    vec![
        GroupConfig {
            id: "words".into(),
            name: "Words".into(),
            default: vec!["plain".into()],
            variant: vec![variant("plain", "Plain"), variant("loud", "Loud")],
            ..Default::default()
        },
        GroupConfig {
            id: "crates".into(),
            name: "Crates".into(),
            pick: Pick::Any,
            variant: vec![variant("one", "One"), variant("two", "Two")],
            ..Default::default()
        },
    ]
}

impl World {
    fn new() -> (Self, Project) {
        let (game, _) = town();
        let dir = tempfile::tempdir().unwrap();
        let root = game.path().to_owned();
        let world = Self {
            dir,
            _game: game,
            root,
        };
        let at = world.dir.path().join("project");
        create_document(
            &world.game(),
            &at,
            &NewDocument {
                name: "Yard".into(),
                id: Some("yard".into()),
                author: String::new(),
            },
        )
        .unwrap();
        let mut project = Project::open(&at).unwrap();
        // The mod itself: another first line, and a crate in the yard.
        let mut ws = project.workspace(&world.game()).unwrap();
        world.words(&mut ws, |t| set_text(t, 0x100, "The mod"));
        world.yard(&mut ws, |g| add_crate(g, 40));
        project.set_variants(groups()).unwrap();
        (world, project)
    }

    fn game(&self) -> GameInstance {
        GameInstance::open(&self.root).unwrap()
    }

    fn words(&self, ws: &mut Workspace, change: impl FnOnce(&mut StringTable)) {
        self.set(ws, LEVEL, STRINGS, |data| edit_table(data, change));
    }

    fn yard(&self, ws: &mut Workspace, change: impl FnOnce(&mut SimGroup)) {
        self.set(ws, YARD, YARD_SIMGROUP, |data| edit_group(data, change));
    }

    fn set(
        &self,
        ws: &mut Workspace,
        name: &str,
        index: usize,
        change: impl FnOnce(&[u8]) -> Vec<u8>,
    ) {
        let game = self.game();
        let at = stream(&game, name);
        let data = change(&ws.current_data(&game, at, index).unwrap());
        ws.set_resources(&game, "edit", at, &[edit(index, data)])
            .unwrap();
    }

    /// Makes the variants of [`groups`].
    fn make_variants(&self, project: &Project, ws: &mut Workspace) {
        let game = self.game();
        let made = |ws: &mut Workspace, group: &str, id: &str, edit: &dyn Fn(&mut Workspace)| {
            let before = ws.state();
            project.edit_variant(&game, ws, group, id).unwrap();
            edit(ws);
            let saved = project.save_variant(ws).unwrap();
            assert_eq!(saved.notes, Vec::<String>::new());
            assert!(saved.file.is_some_and(|f| f.is_file()));
            assert_eq!(saved.resources, 1);
            assert_eq!(ws.state(), before, "the workspace is the mod again");
        };
        made(ws, "words", "loud", &|ws| {
            self.words(ws, |t| set_text(t, 0x101, "THE VARIANT"))
        });
        made(ws, "crates", "one", &|ws| {
            self.yard(ws, |g| add_crate(g, 41))
        });
        made(ws, "crates", "two", &|ws| {
            self.yard(ws, |g| add_crate(g, 42))
        });
    }

    fn build(&self, project: &Project, ws: &Workspace, name: &str) -> PathBuf {
        let out = self.dir.path().join(name);
        let report = project.build_mod(ws, &out, None).unwrap();
        assert_eq!(report.format_version, VARIANTS_VERSION);
        assert_eq!((report.variant_groups, report.variants), (2, 4));
        assert_eq!(report.notes, Vec::<String>::new());
        out
    }

    fn install(&self, file: &Path, choice: &[&str]) -> crate::mods::manager::InstallReport {
        let game = self.game();
        let mut mods = ModManager::open(&game).unwrap();
        let report = mods
            .install_file_with(&game, file, true, &parse_choice(choice).unwrap())
            .unwrap();
        self.apply();
        report
    }

    fn apply(&self) {
        let game = self.game();
        ModManager::open(&game)
            .unwrap()
            .apply(&game, ModApplyOptions::default())
            .unwrap();
    }

    /// The two lines and whether the crates 40, 41 and 42 are in the game.
    fn in_game(&self) -> ([String; 2], [bool; 3]) {
        let game = self.game();
        let table = StringTable::parse(&game_data(&game, LEVEL, STRINGS)).unwrap();
        let line = |hash: u32| table.strings[0][table.find(hash).unwrap()].clone();
        let group = SimGroup::parse(&game_data(&game, YARD, YARD_SIMGROUP)).unwrap();
        let has = |n: u8| {
            let guid = crate::mods::fold::tests::guid(n);
            group.objects.iter().any(|o| o.guid == guid)
        };
        ([line(0x100), line(0x101)], [has(40), has(41), has(42)])
    }
}

const GAME_LINE: &str = "The line number 1 of the game";

#[test]
fn a_mod_with_variants_from_the_project_to_the_game() {
    let (world, project) = World::new();
    let mut ws = project.workspace(&world.game()).unwrap();
    world.make_variants(&project, &mut ws);
    let file = world.build(&project, &ws, "yard.zip");

    // Without a word from the player: the defaults.
    let report = world.install(&file, &[]);
    assert_eq!(report.choice, ["Words: Plain", "Crates: \u{2014}"]);
    let line = |a: &str, b: &str| [a.to_owned(), b.to_owned()];
    assert_eq!(
        world.in_game(),
        (line("The mod", GAME_LINE), [true, false, false])
    );
    // Another choice, both groups at once; nothing is a conflict of the mod
    // with itself.
    let game = world.game();
    let mut mods = ModManager::open(&game).unwrap();
    let wanted = parse_choice(&["words=loud", "crates=two,one"]).unwrap();
    assert!(mods.choose("yard", &wanted).unwrap());
    assert!(!mods.choose("yard", &wanted).unwrap(), "chosen already");
    assert_eq!(mods.conflicts(&game, false).unwrap(), []);
    assert_eq!(mods.check_mods(&game, &[0]).unwrap(), []);
    world.apply();
    assert_eq!(
        world.in_game(),
        (line("The mod", "THE VARIANT"), [true, true, true])
    );
    // It is in the registry, and an update keeps it.
    let mods = ModManager::open(&world.game()).unwrap();
    assert_eq!(mods.get("yard").unwrap().choice, wanted_sorted());
    drop(mods);
    world.install(&file, &[]);
    assert_eq!(world.in_game().1, [true, true, true]);
    // One group is changed, the other stays.
    world.install(&file, &["crates="]);
    assert_eq!(
        world.in_game(),
        (line("The mod", "THE VARIANT"), [true, false, false])
    );
    // The file made of the installed mod has every variant.
    let mods = ModManager::open(&world.game()).unwrap();
    let copy = world.dir.path().join("copy.zip");
    mods.export("yard", &copy).unwrap();
    let mut copy = ModArchive::open(&copy).unwrap();
    copy.verify().unwrap();
    assert_eq!(copy.manifest(), ModArchive::open(&file).unwrap().manifest());
}

/// Cancelled anywhere, a variant is open with its part in the workspace, or
/// is not; the same for saving it.
#[test]
fn a_variant_is_opened_and_saved_whole_or_not_at_all() {
    use crate::work::cancel_tests::at_every_place;
    let (world, project) = World::new();
    let game = world.game();
    let mut ws = project.workspace(&game).unwrap();
    world.make_variants(&project, &mut ws);
    let base = ws.state();
    let ws = std::cell::RefCell::new(ws);
    at_every_place(
        world.dir.path(),
        || {
            let mut ws = ws.borrow_mut();
            (project.edit_variant(&game, &mut ws, "words", "loud")).map(|_| ())
        },
        || {
            assert_eq!(ws.borrow().state(), base);
            assert!(project.open_variant().unwrap().is_none());
        },
    );
    world.words(&mut ws.borrow_mut(), |t| set_text(t, 0x101, "Louder"));
    let edited = ws.borrow().state();
    at_every_place(
        world.dir.path(),
        || project.save_variant(&mut ws.borrow_mut()).map(|_| ()),
        || {
            assert_eq!(ws.borrow().state(), edited);
            assert!(project.open_variant().unwrap().is_some());
        },
    );
    assert_eq!(ws.borrow().state(), base);
}

fn wanted_sorted() -> crate::mods::Choice {
    parse_choice(&["words=loud", "crates=one,two"]).unwrap()
}

#[test]
fn what_cannot_be_chosen_is_refused_and_an_update_says_what_it_dropped() {
    let (world, mut project) = World::new();
    let game = world.game();
    let mut ws = project.workspace(&game).unwrap();
    world.make_variants(&project, &mut ws);
    let file = world.build(&project, &ws, "yard.zip");
    let mut mods = ModManager::open(&game).unwrap();
    for (wrong, says) in [
        ("colour=red", "it has words, crates"),
        ("words=quiet", "it has plain, loud"),
        ("words=plain,loud", "takes one variant, not 2"),
        ("words=", "takes one variant, not 0"),
    ] {
        let choice = parse_choice(&[wrong]).unwrap();
        let error = mods
            .install_file_with(&game, &file, true, &choice)
            .unwrap_err()
            .to_string();
        assert!(error.contains(says), "{wrong}: {error}");
        assert!(mods.get("yard").is_none(), "nothing is installed");
    }
    world.install(&file, &["words=loud", "crates=two"]);

    // The next version has no variant "loud" and a new group.
    let mut next = groups();
    next[0].variant.remove(1);
    next.push(GroupConfig {
        id: "more".into(),
        name: "More".into(),
        variant: vec![variant("no", "No")],
        ..Default::default()
    });
    project.set_variants(next).unwrap();
    let out = world.dir.path().join("next.zip");
    project.build_mod(&ws, &out, None).unwrap();
    let report = world.install(&out, &[]);
    assert_eq!(report.choice, ["Words: Plain", "Crates: Two", "More: No"]);
    let told = report.warnings.join("\n");
    assert!(
        told.contains("`loud` you chose is no longer in the mod"),
        "{told}"
    );
    assert!(told.contains("something new to choose: More"), "{told}");
}

#[test]
fn older_programs_refuse_what_they_would_do_wrong() {
    let (world, project) = World::new();
    let game = world.game();
    let mut ws = project.workspace(&game).unwrap();
    world.make_variants(&project, &mut ws);
    let file = world.build(&project, &ws, "yard.zip");
    let archive = ModArchive::open(&file).unwrap();
    let json = serde_json::to_vec(archive.manifest()).unwrap();
    let error = ModManifest::parse_up_to(&json, 8).unwrap_err().to_string();
    assert!(error.contains('9'), "{error}");
    let error = ProjectConfig::read_up_to(project.root(), 2).unwrap_err();
    assert!(error.to_string().contains("format 3"), "{error}");

    // A registry an older program wrote has no choice: said, not hidden.
    world.install(&file, &["words=loud"]);
    let registry = world.root.join("_doctor_toolkit/mods/registry.json");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&registry).unwrap()).unwrap();
    json["mods"][0]
        .as_object_mut()
        .unwrap()
        .remove("choice")
        .unwrap();
    std::fs::write(&registry, serde_json::to_vec(&json).unwrap()).unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    assert!(mods.get("yard").unwrap().choice_lost);
    let checks = mods.check_mods(&game, &[0]).unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].problem, crate::mods::manager::Problem::ChoiceLost);
    mods.choose("yard", &parse_choice(&["words=loud"]).unwrap())
        .unwrap();
    assert!(
        !ModManager::open(&game)
            .unwrap()
            .get("yard")
            .unwrap()
            .choice_lost
    );

    // Without variants everything is written as before.
    let mut project = Project::open(project.root()).unwrap();
    project.set_variants(Vec::new()).unwrap();
    let text = std::fs::read_to_string(project.root().join(PROJECT_FILE)).unwrap();
    assert!(
        text.contains("format = 1") && !text.contains("variants"),
        "{text}"
    );
    let plain = world.dir.path().join("plain.zip");
    let report = project.build_mod(&ws, &plain, None).unwrap();
    assert!(report.format_version < VARIANTS_VERSION);
}

#[test]
fn an_open_variant_is_edited_again_and_keeps_the_mod_apart() {
    let (world, project) = World::new();
    let game = world.game();
    let mut ws = project.workspace(&game).unwrap();
    world.make_variants(&project, &mut ws);
    let base = ws.state();

    project
        .edit_variant(&game, &mut ws, "crates", "one")
        .unwrap();
    let yard = key(&game, YARD, YARD_SIMGROUP);
    let group = SimGroup::parse(&ws.data(&yard).unwrap().unwrap()).unwrap();
    object(&group, 41);
    // Neither built nor opened twice meanwhile; the history stays.
    let out = world.dir.path().join("no.zip");
    let error = project.build_mod(&ws, &out, None).unwrap_err().to_string();
    assert!(error.contains("is open for editing"), "{error}");
    assert!(
        project
            .edit_variant(&game, &mut ws, "words", "loud")
            .is_err()
    );
    assert!(ws.forget_history(0).is_err());
    // The mod's own crate goes in this variant.
    world.yard(&mut ws, |g| {
        let at = object(g, 40);
        g.remove_object(at).unwrap();
    });
    project.save_variant(&mut ws).unwrap();
    assert_eq!(ws.state(), base);
    let file = world.build(&project, &ws, "yard.zip");
    world.install(&file, &["crates=one"]);
    assert_eq!(world.in_game().1, [false, true, false]);

    // Closing gives up the edits, and undo brings them back.
    project
        .edit_variant(&game, &mut ws, "crates", "two")
        .unwrap();
    world.yard(&mut ws, |g| add_crate(g, 43));
    project.close_variant(&mut ws).unwrap();
    assert_eq!(ws.state(), base);
    assert!(project.open_variant().unwrap().is_none());
    ws.undo().unwrap().unwrap();
    assert_ne!(ws.state(), base);
    ws.redo().unwrap().unwrap();

    // The mod changed after its variants were made: the build says so.
    world.words(&mut ws, |t| set_text(t, 0x102, "Later"));
    let out = world.dir.path().join("stale.zip");
    let report = project.build_mod(&ws, &out, None).unwrap();
    assert!(
        report.notes.is_empty(),
        "a delta still fits: {:?}",
        report.notes
    );
}

/// A variant kept whole takes back what the mod changed since: said when the
/// mod is built.
#[test]
fn a_variant_kept_whole_goes_stale() {
    let (world, mut project) = World::new();
    project.config.build.deltas = false;
    let game = world.game();
    let mut ws = project.workspace(&game).unwrap();
    world.make_variants(&project, &mut ws);
    let out = world.dir.path().join("a.zip");
    let notes = project.build_mod(&ws, &out, None).unwrap().notes;
    // Both crates replace the yard: only the later one would be there.
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("Crates: Two") && notes[0].contains("Crates: One"));
    world.words(&mut ws, |t| set_text(t, 0x102, "Later"));
    let out = world.dir.path().join("b.zip");
    let notes = project.build_mod(&ws, &out, None).unwrap().notes;
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(
        notes
            .iter()
            .any(|n| n.contains("`loud`") && n.contains("save it again"))
    );
}

#[test]
fn release_check_tries_every_variant() {
    use crate::release::{Params, Source, check};

    let (world, project) = World::new();
    let game = world.game();
    let mut ws = project.workspace(&game).unwrap();
    world.make_variants(&project, &mut ws);
    let run = |ws: &Workspace| {
        let source = Source::Project {
            project: &project,
            ws,
        };
        check(&game, source, &Params::default(), &mut |_| {}).unwrap()
    };
    let report = run(&ws);
    let trial = report.trial.clone().unwrap();
    assert_eq!(
        trial.variants,
        ["Words: Loud", "Crates: One", "Crates: Two", "Crates: all"]
    );
    assert!(report.ok && trial.restored, "{report:#?}");

    // One variant that is broken: named, and the others are not blamed.
    project
        .edit_variant(&game, &mut ws, "crates", "two")
        .unwrap();
    world.set(&mut ws, YARD, YARD_SIMGROUP, |_| vec![7; 90]);
    project.save_variant(&mut ws).unwrap();
    let report = run(&ws);
    let errors: Vec<&str> = report
        .issues
        .iter()
        .filter(|i| i.level == crate::release::Level::Error)
        .map(|i| i.what.as_str())
        .collect();
    assert!(!report.ok && !errors.is_empty(), "{report:#?}");
    let blamed = |e: &&str| e.contains("Crates: Two") || e.contains("Crates: all");
    assert!(errors.iter().all(blamed), "{errors:#?}");
}

/// A mod made of the project's workspace by itself says that the variants
/// are not in it, and is not made with an open one mixed in.
#[test]
fn a_mod_of_the_bare_workspace_tells_of_the_variants() {
    let (world, project) = World::new();
    let game = world.game();
    let mut ws = project.workspace(&game).unwrap();
    let info = ModInfo {
        id: "other".into(),
        name: "Other".into(),
        version: "1.0".into(),
        ..Default::default()
    };
    let out = world.dir.path().join("other.zip");
    let build = |ws: &Workspace| mods::build_from_workspace(ws, &info, None, None, &out);
    let report = build(&ws).unwrap();
    assert!(report.notes.iter().any(|n| n.contains("has variants")));
    let mut manager = ModManager::open(&game).unwrap();
    let report = manager.install_workspace(&game, &ws, &info, None).unwrap();
    assert!(report.warnings.iter().any(|n| n.contains("has variants")));
    project
        .edit_variant(&game, &mut ws, "words", "loud")
        .unwrap();
    let error = build(&ws).unwrap_err().to_string();
    assert!(error.contains("open for editing"), "{error}");
    assert!(manager.install_workspace(&game, &ws, &info, None).is_err());
}
