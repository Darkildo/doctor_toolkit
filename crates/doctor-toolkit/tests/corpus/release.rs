//! The release check against the original game: what the game's own files
//! have must not be an error of a mod.

use std::collections::BTreeMap;

use doctor_toolkit::create::{TYPE_MATERIAL, TYPE_SIMGROUP};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::ModInfo;
use doctor_toolkit::release::{self, Code, Level, Params, Report, Source};
use doctor_toolkit::resource::dlg::TYPE_DLG;
use doctor_toolkit::text::TYPE_LH2;
use doctor_toolkit::workspace::{NewResourceEdit, ResourceEdit, StorageChoice, Workspace};

use super::game_dir;

fn check(game: &GameInstance, ws: &Workspace, dir: &std::path::Path) -> Report {
    let info = ModInfo {
        id: "corpus".into(),
        name: "Corpus".into(),
        version: "1.0.0".into(),
        author: "test".into(),
        description: "The game's own resources again.".into(),
        ..ModInfo::default()
    };
    let source = Source::Workspace {
        ws,
        info: &info,
        keys: None,
    };
    let params = Params {
        dir: Some(dir.to_path_buf()),
        ..Params::default()
    };
    release::check(game, source, &params, &mut |_| {}).unwrap()
}

fn counts(report: &Report) -> BTreeMap<(Level, &'static str), usize> {
    let mut out = BTreeMap::new();
    for i in &report.issues {
        *out.entry((i.level, i.code.name())).or_default() += 1;
    }
    out
}

/// Copies of the game's own resources under new ids, added to the streams
/// they are in: every dialogue and string table, the logic with variables,
/// materials. All of it counts as new, nothing of it is an error.
#[test]
fn the_games_own_resources_are_no_errors() {
    let Some(dir) = game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(temp.path().join("ws"), &game).unwrap();
    let mut edits = Vec::new();
    let mut seen: BTreeMap<u32, usize> = BTreeMap::new();
    for e in &index.entries {
        let every = match e.header.type_id {
            TYPE_DLG | TYPE_LH2 => 1,
            TYPE_SIMGROUP => 8,
            TYPE_MATERIAL => 400,
            _ => continue,
        };
        let n = seen.entry(e.header.type_id).or_default();
        *n += 1;
        if !n.is_multiple_of(every) {
            continue;
        }
        let mut header = e.header;
        header.ids = std::array::from_fn(|i| 0xd0c0_0000 + (edits.len() * 4 + i) as u32);
        let file = game.open_stream(e.stream as usize).unwrap();
        edits.push(NewResourceEdit {
            stream: game.streams()[e.stream as usize].stream_name(),
            header,
            data: file.resource_data(e.resource as usize).unwrap(),
            storage: StorageChoice::Keep,
            before: None,
        });
    }
    println!("{} resources, {seen:?}", edits.len());
    ws.add_resources(&game, "copies", &edits).unwrap();
    let report = check(&game, &ws, temp.path());
    println!("{:#?}", counts(&report));
    for i in report.issues.iter().filter(|i| i.level != Level::Advice) {
        println!("{:?} {} {}: {}", i.level, i.code.name(), i.place, i.what);
    }
    let errors: Vec<_> = report
        .issues
        .iter()
        .filter(|i| i.level == Level::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "{} errors, first: {:#?}",
        errors.len(),
        &errors[..errors.len().min(12)]
    );
    // Not many remarks about the game's own work either: empty strings,
    // letters its fonts do not have, and what is wrong with its own
    // dialogues (lost nodes in 16 of them, options without a text), 61 in all.
    assert!(report.warnings < 70, "{} warnings", report.warnings);
    assert!(report.advice < 10, "{} advice", report.advice);
    let trial = report.trial.unwrap();
    println!("{trial:?}");
    assert!(trial.restored);
    assert_eq!(trial.resources_read, edits.len());
}

/// A small edit of the game: the installation goes into the copy and out.
#[test]
fn a_mod_of_one_text_passes() {
    let Some(dir) = game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(temp.path().join("ws"), &game).unwrap();
    let e = index
        .entries
        .iter()
        .find(|e| e.header.type_id == TYPE_LH2)
        .unwrap();
    let stream = game.open_stream(e.stream as usize).unwrap();
    let mut table = doctor_toolkit::resource::lh2::StringTable::parse(
        &stream.resource_data(e.resource as usize).unwrap(),
    )
    .unwrap();
    table.strings[0][0] = "A mod was here".into();
    let edit = ResourceEdit {
        index: e.resource as usize,
        data: table.to_bytes().unwrap(),
        storage: StorageChoice::Keep,
    };
    ws.set_resources(&game, "text", e.stream as usize, &[edit])
        .unwrap();
    let report = check(&game, &ws, temp.path());
    println!("{:#?}", report.issues);
    assert!(report.ok);
    assert!(report.issues.iter().all(|i| i.code != Code::NotTried));
    let trial = report.trial.unwrap();
    println!("{trial:?}");
    assert!(trial.restored && trial.files_compared > 1000);
}

/// The rule about objects that break (`level::compat::model_problem`) over
/// every object of the game with a model.
#[test]
fn no_object_of_the_game_is_refused_its_own_model() {
    use doctor_toolkit::level::compat;
    use doctor_toolkit::resource::metamodel::MetaModel;
    use doctor_toolkit::resource::simgroup::SimGroup;
    let Some(dir) = game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let mut models: BTreeMap<u32, Option<MetaModel>> = BTreeMap::new();
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    let mut objects = 0;
    for e in &index.entries {
        if e.header.type_id != TYPE_SIMGROUP {
            continue;
        }
        let file = game.open_stream(e.stream as usize).unwrap();
        let Ok(group) = SimGroup::parse(&file.resource_data(e.resource as usize).unwrap()) else {
            continue;
        };
        for (i, o) in group.objects.iter().enumerate() {
            let Some(id) = group.model(o) else {
                continue;
            };
            let model = models
                .entry(id)
                .or_insert_with(|| compat::find_metamodel(&game, &index, None, id).unwrap());
            let Some(model) = model else { continue };
            objects += 1;
            if let Some(problem) = compat::model_problem(&group, i, model) {
                // Without the number of the object: the same ones together.
                let what = problem.split_once(" (").map_or("", |(_, rest)| rest);
                *found.entry(what.to_owned()).or_default() += 1;
            }
        }
    }
    println!("{objects} objects with a model; refused: {found:#?}");
    assert!(objects > 10_000, "{objects}");
    assert!(found.is_empty(), "{found:?}");
}
