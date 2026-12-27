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
        story: None,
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

#[test]
fn profile_and_play_agree_on_whole_replacements_and_reject_a_removed_mod() -> Result<()> {
    use crate::mods::layers::Layers;
    use crate::play::overlay::{Overlay, Source};

    let dir = tempfile::tempdir().unwrap();
    let game = setup(&dir.path().join("game"))?;
    let text = game.find_stream(mini::TEXT).unwrap();
    let mut lower = Workspace::for_project(&game, &dir.path().join("lower"))?;
    lower.set_string_table(&game, text, 0, &mini::sample_table(["Mod", "No"]))?;
    let mut mods = ModManager::open(&game)?;
    mods.install_workspace(
        &game,
        &lower,
        &ModInfo {
            id: "lower".into(),
            name: "Lower".into(),
            version: "1.0".into(),
            ..Default::default()
        },
        None,
    )?;
    drop(mods);

    let doc = project(&game, &dir.path().join("project"))?;
    let mut ws = doc.workspace(&game)?;
    ws.set_string_table(&game, text, 0, &mini::sample_table(["Yes", "Project"]))?;
    let key = &ws.changes().next().unwrap().key;
    let mut p = profile(&game);
    p.mods.push("lower".into());
    let review = Review::read(&doc, &p)?;
    let preview = Layers::with_mods(&game, Some(&ws), Some(&doc), &p.mods)?.read(key)?;
    // A delta would be larger than this two-line resource. The project's
    // whole replacement supersedes the earlier mod, including its first line.
    let expected = mini::sample_table(["Yes", "Project"]).to_bytes()?;
    assert_eq!(preview.contributors, ["project"]);
    assert_eq!(preview.data.as_deref(), Some(expected.as_slice()));
    let read = |folder: &Path| -> Result<Vec<u8>> {
        let copy = GameInstance::open(folder)?;
        copy.open_stream(copy.find_stream(mini::TEXT).unwrap())?
            .resource_data(0)
    };
    let overlay = Overlay::build(
        &game,
        Some(&Source::Project(doc.root().to_path_buf())),
        None,
        &dir.path().join("overlay"),
    )?;
    assert_eq!(read(&overlay.dir().join("game"))?, expected);
    overlay.remove()?;
    let copy = tempfile::tempdir().unwrap();
    mini::write_game(copy.path())?;
    review.stage(&copy)?;
    assert_eq!(read(copy.path())?, expected);

    ModManager::open(&game)?.uninstall("lower")?;
    let stale = tempfile::tempdir().unwrap();
    mini::write_game(stale.path())?;
    assert!(review.stage(&stale).is_err());
    assert!(!stale.path().join("_doctor_toolkit").exists());
    assert_eq!(
        read(game.root())?,
        mini::sample_table(["Yes", "No"]).to_bytes()?
    );
    Ok(())
}

#[test]
fn repeat_checks_the_project_installation_method_and_saved_profile_after_restart() -> Result<()> {
    use crate::play::LaunchMethod;
    let dir = tempfile::tempdir().unwrap();
    let game = setup(&dir.path().join("game"))?;
    let doc = project(&game, &dir.path().join("one"))?;
    let other = project(&game, &dir.path().join("two"))?;
    let settings = dir.path().join("settings");
    let mut list = Profiles::load(&doc, &settings)?;
    let mut p = profile(&game);
    list.add(p.clone());
    list.save()?;
    let review = Review::read(&doc, &p)?;
    let original = Receipt::from_review(&review, &LaunchMethod::Direct, &"base")?;
    assert!(list.last_launch()?.is_none());
    list.record_launch(&original)?;
    drop(list);
    let last = Profiles::load(&doc, &settings)?.last_launch()?.unwrap();
    assert!(Profiles::load(&other, &settings)?.last_launch()?.is_none());
    assert!(last.changes(&original).is_empty());
    assert_eq!(
        last.changes(&Receipt::from_review(&review, &LaunchMethod::Auto, &"new")?),
        [Changed::Installation, Changed::Method]
    );
    p.start.windowed = Some(true);
    let next = Review::read(&doc, &p)?;
    assert_eq!(
        last.changes(&Receipt::from_review(
            &next,
            &LaunchMethod::Direct,
            &"base"
        )?),
        [Changed::Profile]
    );
    doc.workspace(&game)?.set_string_table(
        &game,
        game.find_stream(mini::TEXT).unwrap(),
        0,
        &mini::sample_table(["Changed", "No"]),
    )?;
    let review = Review::read(&doc, &profile(&game))?;
    assert_eq!(
        last.changes(&Receipt::from_review(
            &review,
            &LaunchMethod::Direct,
            &"base"
        )?),
        [Changed::Project]
    );
    Ok(())
}
