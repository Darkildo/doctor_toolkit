use super::*;
use crate::{
    asset_db::Database,
    game::GameInstance,
    mods::{ModInfo, ModManager},
    project::{NewDocument, create_document},
    testing as mini,
    workspace::Workspace,
};

fn profile(game: &GameInstance) -> TestProfile {
    TestProfile {
        name: "Тест".into(),
        installation: game.root().to_owned(),
        mods: Vec::new(),
        start: StartOptions::default(),
    }
}

fn project(game: &GameInstance, dir: &Path) -> Result<Project> {
    create_document(
        game,
        dir,
        &NewDocument {
            name: "Project".into(),
            id: Some("project".into()),
            author: String::new(),
        },
    )
}

fn setup(dir: &Path) -> Result<GameInstance> {
    mini::write_game(dir)?;
    GameInstance::open(dir)
}

#[test]
fn profiles_are_local_named_and_bound_to_the_project_path_id_and_snapshot() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let game = setup(&dir.path().join("game"))?;
    let settings = dir.path().join("settings");
    let a = project(&game, &dir.path().join("проект 1"))?;
    let b = project(&game, &dir.path().join("проект 2"))?;
    let mut profiles = Profiles::load(&a, &settings)?;
    let mut stale = profiles.clone();
    assert!(profiles.active().is_none() && !settings.exists());
    profiles.add(profile(&game));
    let mut city = profile(&game);
    city.name = "Level".into();
    city.mods = vec!["second".into(), "first".into()];
    city.start.streams = vec![mini::LEVEL.to_string()];
    profiles.add(city.clone());
    profiles.save()?;
    assert!(stale.save().is_err());
    let mut loaded = Profiles::load(&a, &settings)?;
    assert_eq!(loaded.active(), Some(&city));
    assert!(Profiles::load(&b, &settings)?.active().is_none());
    for id in [true, false] {
        let mut other = a.clone();
        if id {
            other.config.project.id = "another".into();
        } else {
            other.config.game.database_sha256 = "b".repeat(64);
        }
        assert!(Profiles::load(&other, &settings)?.active().is_none());
    }
    loaded.active_mut().unwrap().name = "   тЕст ".into();
    assert!(loaded.save().is_err());
    loaded.remove_active();
    loaded.save()?;
    assert_eq!(
        Profiles::load(&a, &settings)?.active(),
        Some(&profile(&game))
    );
    assert!(!game.root().join("_doctor_toolkit").exists());
    Ok(())
}

#[test]
fn snapshot_project_requires_the_exact_copy_and_applies_project_only_there() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let game = setup(&dir.path().join("game"))?;
    let db = GameInstance::from_database(Database::build(&game, &dir.path().join("db"))?);
    let doc = project(&db, &dir.path().join("project"))?;
    let mut ws = doc.workspace(&db)?;
    let expected = mini::sample_table(["Edited", "No"]);
    ws.set_string_table(&db, db.find_stream(mini::TEXT).unwrap(), 0, &expected)?;
    let mut p = profile(&game);
    p.start.windowed = Some(true);
    p.start.streams.push(mini::LEVEL.into());
    let review = Review::read(&doc, &p)?;
    let wrong = tempfile::tempdir().unwrap();
    mini::write_game(wrong.path())?;
    mini::write_extra_streams(wrong.path())?;
    assert!(review.stage(&wrong).is_err());
    assert!(!wrong.path().join("_doctor_toolkit").exists());
    let copy = tempfile::tempdir().unwrap();
    mini::write_game(copy.path())?;
    review.stage(&copy)?;
    let applied = GameInstance::open(copy.path())?;
    assert_eq!(
        applied
            .open_stream(applied.find_stream(mini::TEXT).unwrap())?
            .resource_data(0)?,
        expected.to_bytes()?
    );
    assert_eq!(
        fs::read_to_string(copy.path().join("cmd.txt")).unwrap(),
        p.start.cmd_txt()?
    );
    assert!(!game.root().join("cmd.txt").exists());
    assert!(!game.root().join("_doctor_toolkit").exists());
    assert_eq!(doc.workspace(&db)?.head(), 1);
    Ok(())
}

#[test]
fn a_new_workspace_revision_or_wrong_installation_invalidates_the_review() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let game = setup(&dir.path().join("game"))?;
    let other = setup(&dir.path().join("other"))?;
    let doc = project(&game, &dir.path().join("project"))?;
    assert!(Review::read(&doc, &profile(&other)).is_err());
    let mut p = profile(&game);
    p.start.streams = vec!["gf2/miami".into(), "gf2/cuba".into()];
    assert!(p.validate().is_err());
    p.start.streams.clear();
    p.mods.push("missing".into());
    assert!(Review::read(&doc, &p).is_err());
    p.mods.clear();
    let review = Review::read(&doc, &p)?;
    let copy = tempfile::tempdir().unwrap();
    mini::write_game(copy.path())?;
    doc.workspace(&game)?.set_string_table(
        &game,
        game.find_stream(mini::TEXT).unwrap(),
        0,
        &mini::sample_table(["Later", "No"]),
    )?;
    assert!(review.stage(&copy).is_err());
    assert!(!copy.path().join("_doctor_toolkit").exists());
    Ok(())
}

#[test]
fn ordered_mods_are_reinstalled_in_the_copy_without_touching_the_registry() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let game = setup(&dir.path().join("game"))?;
    let doc = project(&game, &dir.path().join("project"))?;
    let mut installed = ModManager::open(&game)?;
    for id in ["first", "second", "disabled"] {
        let mut ws = Workspace::for_project(&game, &dir.path().join(id))?;
        ws.set_string_table(
            &game,
            game.find_stream(mini::TEXT).unwrap(),
            0,
            &mini::sample_table([id, "No"]),
        )?;
        let mut info = ModInfo {
            name: id.into(),
            id: id.into(),
            version: "1.0".into(),
            whole_resources: true,
            ..Default::default()
        };
        if id == "first" {
            info.relations.load_after.push("second".into());
        }
        installed.install_workspace(&game, &ws, &info, None)?;
    }
    installed.set_enabled("second", false)?;
    let before = installed.arrangement();
    drop(installed);
    let mut p = profile(&game);
    p.mods = vec!["first".into(), "second".into()];
    assert!(Review::read(&doc, &p).is_err());
    p.mods.reverse();
    assert_eq!(p.available_mods("project")?.len(), 3);
    let copy = tempfile::tempdir().unwrap();
    mini::write_game(copy.path())?;
    Review::read(&doc, &p)?.stage(&copy)?;
    let applied = GameInstance::open(copy.path())?;
    let mods = ModManager::open_read_only(&applied)?;
    assert_eq!(
        mods.mods().iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
        p.mods
    );
    assert_eq!(
        applied
            .open_stream(applied.find_stream(mini::TEXT).unwrap())?
            .resource_data(0)?,
        mini::sample_table(["first", "No"]).to_bytes()?
    );
    assert_eq!(ModManager::open_read_only(&game)?.arrangement(), before);
    assert_eq!(
        game.open_stream(game.find_stream(mini::TEXT).unwrap())?
            .resource_data(0)?,
        mini::sample_table(["Yes", "No"]).to_bytes()?
    );
    Ok(())
}

#[cfg(any(windows, unix))]
#[test]
fn links_into_the_installation_are_refused_before_any_write() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let game = setup(&dir.path().join("game"))?;
    let doc = project(&game, &dir.path().join("project"))?;
    let review = Review::read(&doc, &profile(&game))?;
    for hard in [false, true] {
        if !cfg!(unix) && !hard {
            continue;
        }
        let copy = tempfile::tempdir().unwrap();
        mini::write_game(copy.path())?;
        if hard {
            fs::hard_link(
                game.root().join("godfather2.exe"),
                copy.path().join("linked"),
            )
            .unwrap();
        } else {
            #[cfg(unix)]
            std::os::unix::fs::symlink(game.root(), copy.path().join("linked")).unwrap();
        }
        assert!(review.stage(&copy).is_err());
        assert!(!copy.path().join("_doctor_toolkit").exists());
    }
    Ok(())
}
