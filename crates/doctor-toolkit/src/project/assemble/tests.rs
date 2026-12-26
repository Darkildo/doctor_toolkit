use super::*;
use crate::{
    asset_db::Database,
    project::{NewDocument, create_document},
    testing::{LEVEL, TEXT, sample_table, write_game},
    toc::Toc,
    workspace::{
        ApplyOptions, ResourceKey,
        tests::{new_resource, new_stream},
    },
};

const EXTRA: &str = "gf2/doctor/props";
const TOC: &str = "gf2/level.toc";

fn fixture(root: &Path) -> Result<(Project, GameInstance, Workspace, GameInstance)> {
    let source = root.join("game");
    write_game(&source)?;
    let native = GameInstance::open(source)?;
    let game = GameInstance::from_database(Database::build(&native, &root.join("db"))?);
    let doc = NewDocument {
        name: "Offline".to_owned(),
        ..Default::default()
    };
    let project = create_document(&game, &root.join("project"), &doc)?;
    let ws = project.workspace(&game)?;
    Ok((project, game, ws, native))
}

fn change_text(game: &GameInstance, ws: &mut Workspace) -> Result<()> {
    let data = sample_table([
        "A long new string that changes the TOC record",
        "Another long string",
    ])
    .to_bytes()?;
    ws.set_resource(game, game.find_stream(TEXT).unwrap(), 0, data, "edit text")?;
    Ok(())
}

fn edit(game: &GameInstance, ws: &mut Workspace) -> Result<()> {
    change_text(game, ws)?;
    let level = game.open_stream(game.find_stream(LEVEL).unwrap())?;
    let key = ResourceKey::new(LEVEL, &level.layout().resources[0].header);
    let mesh = ResourceKey::new(LEVEL, &level.layout().resources[3].header);
    ws.remove_resources(
        game,
        "remove paired texture and non-adjacent mesh",
        &[key, mesh],
    )?;
    // Only the chosen mesh key is an explicit removal for mod resolution.
    assert_eq!(ws.removed().len(), 3);
    let catalog = crate::asset_catalog::Catalog::build(game, Some(ws))?;
    for i in [0, 1, 3, 8] {
        let key = ResourceKey::new(LEVEL, &level.layout().resources[i].header);
        assert!(catalog.group_for(&key).is_none());
    }
    ws.add_stream(game, new_stream(EXTRA, true))?;
    let data = sample_table(["One", "Two"]).to_bytes()?;
    ws.add_resources(
        game,
        "add tables",
        &[
            new_resource(LEVEL, b"lh2", 0xCA, &data),
            new_resource(EXTRA, b"lh2", 0xCB, &data),
        ],
    )?;
    Ok(())
}

#[test]
fn original_and_new_streams_match_native_apply_then_reuse_and_retire() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let (project, game, mut ws, native) = fixture(tmp.path())?;
    let mut installed = Workspace::for_game(&native, None)?;
    edit(&native, &mut installed)?;
    installed.apply(&native, ApplyOptions::default())?;
    let out = tmp.path().join("assembly");
    edit(&game, &mut ws)?;
    let first = project.assemble(&game, &ws, &out)?;
    assert_eq!(first.written.len(), 4, "{first:?}");
    let mut snapshot = BTreeMap::new();
    for rel in &first.written {
        let path = out.join(rel);
        assert_eq!(
            fs::read(&path).unwrap(),
            fs::read(native.root().join(rel)).unwrap(),
            "{rel}"
        );
        snapshot.insert(
            path.clone(),
            fs::metadata(&path).unwrap().modified().unwrap(),
        );
    }
    let original = game.open_stream(game.find_stream(LEVEL).unwrap())?;
    let assembled = StreamLayout::parse(&fs::read(out.join(format!("{LEVEL}.str"))).unwrap())?;
    for i in [0, 1, 3, 8] {
        let key = ResourceKey::new(LEVEL, &original.layout().resources[i].header);
        assert!(key.find_in(&assembled).is_none(), "{key}");
    }
    let table = Toc::parse(&fs::read(out.join(TOC)).unwrap())?;
    assert!(table.find_file(EXTRA).is_some());
    let again = project.assemble(&game, &ws, &out)?;
    assert_eq!(again.reused, first.written);
    assert!(again.written.is_empty());
    for (path, time) in snapshot {
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), time);
    }
    ws.remove_stream(EXTRA)?;
    let fewer = project.assemble(&game, &ws, &out)?;
    assert_eq!(fewer.removed, [format!("{EXTRA}.str")]);
    assert_eq!(fewer.written, [TOC]);
    assert_eq!(fewer.reused.len(), 2);
    let table = Toc::parse(&fs::read(out.join(TOC)).unwrap())?;
    assert!(table.find_file(EXTRA).is_none());
    while ws.undo()?.is_some() {}
    let empty = project.assemble(&game, &ws, &out)?;
    assert_eq!(empty.removed.len(), 3);
    for rel in first.written {
        assert!(!out.join(rel).exists());
    }
    game.database().unwrap().verify()?;
    Ok(())
}

#[test]
fn rejects_stale_workspaces_foreign_outputs_and_changed_files() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let (p, g, mut ws, native) = fixture(tmp.path())?;
    let out = tmp.path().join("out");
    let stale = ws.clone();
    change_text(&g, &mut ws)?;
    assert!(p.assemble(&g, &stale, &out).is_err());
    assert!(p.assemble(&g, &ws, &tmp.path().join("db/output")).is_err());
    assert!(p.assemble(&g, &ws, native.root()).is_err());
    let result = p.assemble(&g, &ws, &out)?;
    assert_eq!(result.written, [format!("{TEXT}.str"), TOC.into()]);
    let other = create_document(
        &g,
        &tmp.path().join("second"),
        &NewDocument {
            name: "Offline".to_owned(),
            ..Default::default()
        },
    )?;
    let other_ws = other.workspace(&g)?;
    assert!(other.assemble(&g, &other_ws, &out).is_err());
    assert!(p.assemble(&g, &other_ws, &out).is_err());
    let path = out.join(format!("{TEXT}.str"));
    fs::write(&path, b"user data").unwrap();
    assert!(p.assemble(&g, &ws, &out).is_err());
    ws.undo()?;
    assert!(p.assemble(&g, &ws, &out).is_err());
    assert_eq!(fs::read(path).unwrap(), b"user data");
    assert!(out.join(TOC).exists());
    Ok(())
}

#[test]
fn failed_write_keeps_previous_outputs_and_manifest() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let (p, g, mut ws, _) = fixture(tmp.path())?;
    // The writes go to the real path: the refused one has to be the same.
    let out = fs::canonicalize(tmp.path()).unwrap().join("out");
    change_text(&g, &mut ws)?;
    let result = p.assemble(&g, &ws, &out)?;
    let snapshot = || {
        result
            .written
            .iter()
            .map(|name| name.as_str())
            .chain([MANIFEST])
            .map(|name| fs::read(out.join(name)).unwrap())
            .collect::<Vec<_>>()
    };
    let previous = snapshot();
    ws.undo()?;
    let blocked = atomic::refuse_writes(&out.join(MANIFEST));
    assert!(p.assemble(&g, &ws, &out).is_err());
    drop(blocked);
    assert_eq!(snapshot(), previous);
    assert_eq!(p.assemble(&g, &ws, &out)?.removed.len(), 2);
    Ok(())
}

#[test]
fn retry_after_first_staging_failure_and_refuse_unrelated_stream() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let (p, g, mut ws, _) = fixture(tmp.path())?;
    // The writes go to the real path: the refused one has to be the same.
    let out = fs::canonicalize(tmp.path()).unwrap().join("out");
    change_text(&g, &mut ws)?;
    let blocked = atomic::refuse_writes(&out.join(MANIFEST));
    assert!(p.assemble(&g, &ws, &out).is_err());
    drop(blocked);
    assert!(!out.join(MANIFEST).exists());
    assert!(!out.join(format!("{TEXT}.str")).exists());
    assert_eq!(p.assemble(&g, &ws, &out)?.written.len(), 2);
    ws.add_stream(&g, new_stream(EXTRA, true))?;
    let user = out.join(format!("{EXTRA}.str"));
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    fs::write(&user, b"unrelated file").unwrap();
    assert!(p.assemble(&g, &ws, &out).is_err());
    assert_eq!(fs::read(&user).unwrap(), b"unrelated file");
    fs::remove_file(user).unwrap();
    assert_eq!(p.assemble(&g, &ws, &out)?.written.len(), 2);
    Ok(())
}

#[test]
fn removing_a_mesh_with_edited_non_adjacent_data_restores_the_edit_on_undo() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let (project, game, mut ws, _) = fixture(tmp.path())?;
    let stream = game.find_stream(LEVEL).unwrap();
    let file = game.open_stream(stream)?;
    let key = |i: usize| ResourceKey::new(LEVEL, &file.layout().resources[i].header);
    let mut data = file.resource_data(8)?;
    data[0] ^= 1;
    ws.set_resource(&game, stream, 8, data.clone(), "edit geometry")?;
    ws.remove_resources(&game, "remove mesh", &[key(3)])?;
    assert_eq!(ws.removed().len(), 2);
    project.assemble(&game, &ws, &tmp.path().join("assembly"))?;
    ws.undo()?;
    assert!(ws.removed().is_empty());
    assert_eq!(ws.data(&key(8))?, Some(data));
    Ok(())
}

#[test]
fn fresh_project_reports_no_changes_without_creating_an_output() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let (project, game, ws, _) = fixture(tmp.path())?;
    let out = tmp.path().join("assembly");
    assert!(!ws.is_saved());
    let error = project.assemble(&game, &ws, &out).unwrap_err().to_string();
    assert!(error.contains("no saved changes"), "{error}");
    assert!(!out.exists());
    assert!(!Workspace::exists(ws.dir()));
    Ok(())
}
