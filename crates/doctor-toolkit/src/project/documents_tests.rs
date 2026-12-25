//! Materials as documents in a project: made, edited, built, taken back from
//! the workspace, and turned from raw data and back.

use super::convert::SourceForm;
use super::tests::{Fixture, entry_of, fixture, states};
use super::*;
use crate::resource::material::{self, Material, ParamEdit, TYPE_MATERIAL};
use crate::testing;

fn text_of(p: &Project, id: &str) -> String {
    std::fs::read_to_string(p.root().join(id)).unwrap()
}

fn replace(p: &Project, id: &str, from: &str, to: &str) {
    let text = text_of(p, id);
    assert!(text.contains(from), "`{from}` in {text}");
    std::fs::write(p.root().join(id), text.replacen(from, to, 1)).unwrap();
}

fn data_of(f: &Fixture, ws: &Workspace) -> Vec<u8> {
    let stream = f.game.find_stream(testing::LEVEL).unwrap();
    ws.current_data(&f.game, stream, testing::MATERIAL).unwrap()
}

#[test]
fn a_material_is_text_that_builds_the_same_bytes() {
    let f = fixture(Default::default());
    let (mut p, game) = (f.project.clone(), &f.game);
    let mut ws = p.workspace(game).unwrap();
    let original = data_of(&f, &ws);
    let (id, entry) = entry_of(&p, "material", "level");
    assert_eq!(entry.kind, Kind::Document);
    assert!(id.ends_with(".json") && entry.base.is_none());
    let text = text_of(&p, &id);
    for part in [
        "\"name\": \"brick_wall\"",
        "\"color\": \"gf_basic\"",
        "\"texture\": \"wall#00000055\"",
        "\"value\": [0.5, 0.25, 1, 1]",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    // A program of before does not take it for something it knows.
    let manifest = text_of(&p, "src/gf2/level.str/stream.toml");
    assert!(manifest.starts_with("format = 4"), "{manifest}");

    let force = BuildOptions {
        force: true,
        ..Default::default()
    };
    let report = p.build(game, &mut ws, &force).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(data_of(&f, &ws), original);

    // A colour, a texture of the game by name, a picture of the project.
    replace(&p, &id, "[0.5, 0.25, 1, 1]", "[1, 0, 0, 1]");
    let (picture, texture) = entry_of(&p, "tg4h", "level");
    let hash = texture.keys[0].ids[3];
    let picture = picture
        .strip_prefix("src/gf2/level.str/")
        .unwrap()
        .to_owned();
    replace(&p, &id, "wall#00000055", &picture);
    let report = p.build(game, &mut ws, &Default::default()).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let m = Material::parse(&data_of(&f, &ws)).unwrap();
    assert_eq!(m.floats("g_Color"), Some(&[1.0, 0.0, 0.0, 1.0][..]));
    assert_eq!(m.textures()[0].1, hash);

    // A mistake is told with the file and changes nothing.
    replace(&p, &id, &picture, "tg4h/not_there.png");
    let report = p.build(game, &mut ws, &Default::default()).unwrap();
    assert_eq!(report.errors.len(), 1);
    assert!(
        report.errors[0].contains("not_there"),
        "{:?}",
        report.errors
    );
    replace(&p, &id, "tg4h/not_there.png", &picture);

    // An edit made in the editor comes back into the document.
    let stream = game.find_stream(testing::LEVEL).unwrap();
    let edit = ParamEdit::parse("g_Color=0,1,0,1").unwrap();
    material::set_params(game, &mut ws, stream, testing::MATERIAL, &[edit], true).unwrap();
    assert_eq!(
        states(&p.status(&ws).unwrap()),
        [(id.clone(), "out of sync")]
    );
    assert_eq!(p.pull(game, &ws, &[]).unwrap(), std::slice::from_ref(&id));
    assert!(text_of(&p, &id).contains("\"value\": [0, 1, 0, 1]"));
    assert_eq!(p.status(&ws).unwrap().to_build(), 0);
}

#[test]
fn raw_entries_turn_into_documents_and_back() {
    let f = fixture(Default::default());
    let (mut p, game) = (f.project.clone(), &f.game);
    let mut ws = p.workspace(game).unwrap();
    let original = data_of(&f, &ws);
    let (document, _) = entry_of(&p, "material", "level");
    let text = text_of(&p, &document);

    // As a project of 1.6 has it.
    let done = p.convert(Some(game), SourceForm::Raw, &[]).unwrap();
    assert_eq!(done.kept, Vec::<String>::new());
    let raw = document.replace(".json", ".bin");
    assert!(done.converted.contains(&(document.clone(), raw.clone())));
    assert_eq!(std::fs::read(p.root().join(&raw)).unwrap(), original);
    assert!(!p.root().join(&document).exists());
    let mut old = Project::open(p.root()).unwrap();
    assert_eq!(old.folders, p.folders);
    assert_eq!(entry_of(&old, "material", "level").1.kind, Kind::Raw);
    assert!(text_of(&old, "src/gf2/level.str/stream.toml").starts_with("format = 1"));
    assert_eq!(states(&old.status(&ws).unwrap()), []);
    let force = BuildOptions {
        force: true,
        ..Default::default()
    };
    let report = old.build(game, &mut ws, &force).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(data_of(&f, &ws), original);

    let only = [raw.clone()];
    let done = old
        .convert(Some(game), SourceForm::Document, &only)
        .unwrap();
    assert_eq!(done.converted, [(raw.clone(), document.clone())]);
    assert_eq!(text_of(&old, &document), text);
    assert_eq!(states(&old.status(&ws).unwrap()), []);

    // A changed file is still to be built after the conversion.
    replace(&old, &document, "[0.5, 0.25, 1, 1]", "[1, 0, 0, 1]");
    let done = old
        .convert(Some(game), SourceForm::Raw, std::slice::from_ref(&document))
        .unwrap();
    assert_eq!(done.converted.len(), 1);
    assert_eq!(
        states(&old.status(&ws).unwrap()),
        [(raw.clone(), "modified")]
    );
    old.build(game, &mut ws, &Default::default()).unwrap();
    let m = Material::parse(&data_of(&f, &ws)).unwrap();
    assert_eq!(m.floats("g_Color"), Some(&[1.0, 0.0, 0.0, 1.0][..]));

    // Data that is no material stays, with the reason; another kind is told.
    std::fs::write(old.root().join(&raw), b"nothing").unwrap();
    let texture = entry_of(&old, "tg4h", "level").0;
    let done = old
        .convert(Some(game), SourceForm::Document, &[raw.clone(), texture])
        .unwrap();
    assert!(done.converted.is_empty());
    assert_eq!(done.kept.len(), 2, "{:?}", done.kept);
    assert_eq!(std::fs::read(old.root().join(&raw)).unwrap(), b"nothing");
}

#[test]
fn a_document_of_the_workspace_changes_by_paths() {
    use crate::import::file::FileTarget;
    use crate::resource::doc::{TreeEdit, ops};
    let f = fixture(Default::default());
    let game = &f.game;
    let mut ws = f.project.workspace(game).unwrap();
    let stream = game.find_stream(testing::LEVEL).unwrap();
    let target = FileTarget::game(game, stream, testing::MATERIAL).unwrap();
    assert_eq!(target.key().type_id, TYPE_MATERIAL);
    let edits = [
        TreeEdit::parse("params/g_Color/value/0=0.75").unwrap(),
        TreeEdit::parse("alpha_test=true").unwrap(),
    ];
    let before = ws.head();
    let done = ops::change(
        game,
        &mut ws,
        target.clone(),
        ops::Change::Edits(&edits),
        true,
        None,
    )
    .unwrap();
    assert!(done.changed && done.skipped.is_empty(), "{done:?}");
    assert_eq!(ws.head(), before + 1);
    let m = Material::parse(&data_of(&f, &ws)).unwrap();
    assert_eq!(m.floats("g_Color").unwrap()[0], 0.75);
    assert_eq!(m.flags & 1, 1);
    // The same again records nothing; a wrong path and another name fail.
    let mut again = |edits: &[TreeEdit]| {
        ops::change(
            game,
            &mut ws,
            target.clone(),
            ops::Change::Edits(edits),
            true,
            None,
        )
    };
    assert!(!again(&edits).unwrap().changed);
    for bad in [
        "params/g_Nothing/value=1",
        "name=other",
        "params/g_Color/value=\"x\"",
    ] {
        assert!(again(&[TreeEdit::parse(bad).unwrap()]).is_err(), "{bad}");
    }
    assert_eq!(ws.head(), before + 1);
}
