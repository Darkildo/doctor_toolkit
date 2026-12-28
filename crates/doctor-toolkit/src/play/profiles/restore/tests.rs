use super::*;
use crate::{
    fault,
    game::GameInstance,
    play::profiles::Review,
    project::{NewDocument, Project, create_document},
    testing as mini,
    workspace::tests::snapshot,
};

struct Fixture {
    root: TempDir,
    project: Project,
    archive: Archive,
    profile: TestProfile,
    base: BTreeMap<String, Option<String>>,
}

fn fresh() -> Result<TempDir> {
    let dir = tempfile::tempdir().unwrap();
    mini::write_game(dir.path())?;
    fs::create_dir(dir.path().join("movies")).unwrap();
    fs::write(dir.path().join("movies/intro.vp6"), b"intro").unwrap();
    Ok(dir)
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir().unwrap();
        let installation = root.path().join("game");
        mini::write_game(&installation)?;
        let game = GameInstance::open(&installation)?;
        let project = create_document(
            &game,
            &root.path().join("project"),
            &NewDocument {
                id: Some("example".into()),
                name: "Example".into(),
                author: String::new(),
            },
        )?;
        let mut profile = TestProfile {
            story: None,
            name: "Город".into(),
            installation,
            mods: vec![],
            start: Default::default(),
        };
        profile.start.windowed = Some(true);
        let archive = Archive::open(&project, &root.path().join("settings"), &profile)?;
        let base = snapshot(fresh()?.path())
            .into_iter()
            .map(|(name, data)| {
                let hash = (!name.ends_with(".vp6")).then(|| sha256_hex(&data));
                (name, hash)
            })
            .collect();
        Ok(Self {
            root,
            project,
            profile,
            archive,
            base,
        })
    }

    fn reopen(&self, profile: &TestProfile) -> Result<Archive> {
        Archive::open(&self.project, &self.root.path().join("settings"), profile)
    }

    fn candidate(&self, text: &str) -> Result<TempDir> {
        let dir = fresh()?;
        fs::write(dir.path().join("cmd.txt"), self.profile.start.cmd_txt()?).unwrap();
        fs::write(dir.path().join("gf2/level.str"), text).unwrap();
        Ok(dir)
    }

    fn confirm(&self, text: &str) -> Result<Build> {
        let first = self.archive.prepare(&self.candidate(text)?, &self.base)?;
        self.archive.launched(&first.id)?;
        self.archive.confirm(&first.id)
    }
}

#[test]
fn restores_the_exact_reviewed_game_without_the_registry() -> Result<()> {
    let f = Fixture::new()?;
    let a = &f.archive;
    assert_eq!(a.history()?, History::default());
    assert!(!f.root.path().join("settings").exists());
    let game = f.project.game(None)?;
    let source = snapshot(game.root());
    let mut ws = f.project.workspace(&game)?;
    ws.set_string_table(
        &game,
        game.find_stream(mini::TEXT).unwrap(),
        0,
        &mini::sample_table(["A much longer edited message", "No"]),
    )?;
    let staged = fresh()?;
    Review::read(&f.project, &f.profile)?.stage(&staged)?;
    assert!(staged.path().join("_doctor_toolkit").exists());
    let expected = snapshot(staged.path());
    let candidate = a.prepare(&staged, &f.base)?;
    assert_eq!(candidate.status, Status::Prepared);
    let changed = expected
        .iter()
        .filter(|(k, v)| {
            f.base.get(*k).and_then(|h| h.as_deref()) != Some(&sha256_hex(v))
                && !k.ends_with(".vp6")
        })
        .collect::<Vec<_>>();
    assert_eq!(candidate.files, changed.len());
    assert_eq!(
        candidate.bytes,
        changed.iter().map(|(_, b)| b.len() as u64).sum::<u64>()
    );
    assert!(a.confirm(&candidate.id).is_err());
    let started = a.launched(&candidate.id)?;
    assert_eq!(started.status, Status::Launched);
    assert_eq!(f.reopen(&f.profile)?.history()?.pending, Some(started));
    assert!(a.restore(&fresh()?, &f.base, &candidate.id).is_err());
    let confirmed = a.confirm(&candidate.id)?;
    assert_eq!(confirmed.status, Status::Confirmed);
    assert!(a.history()?.pending.is_none());
    drop(staged);
    ws.undo()?;
    let clean = fresh()?;
    assert_eq!(a.restore(&clean, &f.base, &confirmed.id)?, confirmed);
    assert_eq!(snapshot(clean.path()), expected);
    assert!(!clean.path().join("_doctor_toolkit").exists());
    assert_eq!(snapshot(game.root()), source);
    Ok(())
}

#[test]
fn changed_media_code_settings_or_base_never_receive_an_old_build() -> Result<()> {
    let f = Fixture::new()?;
    let confirmed = f.confirm("first")?;
    let a = &f.archive;
    for file in [
        "gf2/level.str",
        "gf2/level.toc",
        "movies/intro.vp6",
        "godfather2.exe",
        "proxy.dll",
        "_doctor_toolkit/config.ini",
    ] {
        let copy = fresh()?;
        let target = copy.path().join(file);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, b"different").unwrap();
        let before = snapshot(copy.path());
        assert!(a.restore(&copy, &f.base, &confirmed.id).is_err(), "{file}");
        assert_eq!(snapshot(copy.path()), before);
    }
    let missing = fresh()?;
    fs::remove_file(missing.path().join("gf2/level.toc")).unwrap();
    assert!(a.restore(&missing, &f.base, &confirmed.id).is_err());
    let mut different = f.profile.clone();
    different.start.windowed = None;
    let other = f.reopen(&different)?;
    assert_eq!(other.history()?, History::default());
    assert!(other.restore(&fresh()?, &f.base, &confirmed.id).is_err());
    let mut forged = f.base.clone();
    forged.insert("gf2/level.str".into(), Some(sha256_hex(b"other")));
    let changed = fresh()?;
    fs::write(changed.path().join("gf2/level.str"), b"other").unwrap();
    assert!(a.restore(&changed, &forged, &confirmed.id).is_err());
    for name in [
        "GODFATH1.VIV",
        "proxy.dll",
        "scripts/test.asi",
        "cmd.txt",
        "godfather2.exe",
    ] {
        let dir = f.candidate("second")?;
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"foreign").unwrap();
        assert!(a.prepare(&dir, &f.base).is_err(), "{name}");
    }
    assert_eq!(a.history()?.confirmed, Some(confirmed));
    Ok(())
}

#[test]
fn a_new_stream_and_its_toc_are_saved_and_damaged_data_never_wins() -> Result<()> {
    let f = Fixture::new()?;
    let a = &f.archive;
    let dir = f.candidate("first")?;
    fs::create_dir(dir.path().join("gf2/new")).unwrap();
    fs::write(dir.path().join("gf2/new/part.STR"), b"new").unwrap();
    fs::write(dir.path().join("gf2/level.toc"), b"table").unwrap();
    let first = a.prepare(&dir, &f.base)?;
    assert_eq!(first.files, 4);
    a.launched(&first.id)?;
    let good = a.confirm(&first.id)?;
    let dest = fresh()?;
    a.restore(&dest, &f.base, &good.id)?;
    assert_eq!(snapshot(dir.path()), snapshot(dest.path()));
    let next = a.prepare(&f.candidate("second")?, &f.base)?;
    a.launched(&next.id)?;
    let path = a.payload(&next.id);
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, bytes).unwrap();
    assert!(a.confirm(&next.id).is_err());
    assert_eq!(a.history()?.confirmed, Some(good.clone()));
    fs::remove_file(path).unwrap();
    assert!(a.confirm(&next.id).is_err());
    fs::remove_file(a.payload(&good.id)).unwrap();
    let copy = fresh()?;
    let before = snapshot(copy.path());
    assert!(a.restore(&copy, &f.base, &good.id).is_err());
    assert_eq!(snapshot(copy.path()), before);
    Ok(())
}

#[test]
fn writer_lock_and_ids_serialize_editors_and_clear_preserves_foreign_files() -> Result<()> {
    let f = Fixture::new()?;
    let a = &f.archive;
    let b = f.reopen(&f.profile)?;
    let first = f.confirm("first")?;
    let lock = a.lock()?;
    assert!(b.prepare(&f.candidate("second")?, &f.base).is_err());
    assert!(b.clear().is_err());
    assert_eq!(b.history()?.confirmed, Some(first.clone()));
    // A concurrent child process may still hold a duplicate when the
    // editor releases its guard. Model that window without forking.
    #[cfg(unix)]
    let _inherited = lock.0.try_clone().unwrap();
    drop(lock);
    let stale = a.prepare(&f.candidate("stale")?, &f.base)?;
    let new = b.prepare(&f.candidate("new")?, &f.base)?;
    assert!(a.launched(&stale.id).is_err());
    assert!(!a.payload(&stale.id).exists());
    let other = a.payload(&"f".repeat(64));
    fs::write(&other, b"mine").unwrap();
    b.clear()?;
    assert_eq!(a.history()?, History::default());
    assert_eq!(fs::read(other).unwrap(), b"mine");
    assert!(!a.payload(&first.id).exists());
    assert!(!a.payload(&new.id).exists());
    // The only way out of an index nobody can read.
    f.confirm("again")?;
    fs::write(a.dir.join(super::storage::INDEX), b"{").unwrap();
    assert!(a.history().is_err());
    b.clear()?;
    assert_eq!(a.history()?, History::default());
    Ok(())
}

#[test]
fn an_interrupted_write_or_full_disk_keeps_the_last_confirmed_bytes() -> Result<()> {
    let f = Fixture::new()?;
    let a = &f.archive;
    let first = f.confirm("first")?;
    let next = f.candidate("second")?;
    for at in 1..=4 {
        fault::arm(Some(fault::Plan::FailFrom(at)));
        let failure = a.prepare(&next, &f.base);
        fault::arm(None);
        assert!(failure.is_err(), "write point {at}");
        assert_eq!(a.history()?.confirmed, Some(first.clone()));
    }
    let id = a.prepare(&next, &f.base)?.id;
    a.launched(&id)?;
    for at in 1..=2 {
        fault::arm(Some(fault::Plan::FailFrom(at)));
        let failure = a.confirm(&id);
        fault::arm(None);
        assert!(failure.is_err(), "promotion point {at}");
    }
    atomic::FULL_DISK.set(true);
    let promotion = a.confirm(&id);
    let prepare = a.prepare(&next, &f.base);
    atomic::FULL_DISK.set(false);
    assert!(promotion.is_err() && prepare.is_err());
    let clean = fresh()?;
    f.reopen(&f.profile)?.restore(&clean, &f.base, &first.id)?;
    assert_eq!(
        snapshot(clean.path()),
        snapshot(f.candidate("first")?.path())
    );
    a.confirm(&id)?;
    assert!(!a.payload(&first.id).exists());
    Ok(())
}

#[test]
fn rejects_links_wrong_folders_and_oversize_changes() -> Result<()> {
    let f = Fixture::new()?;
    let a = &f.archive;
    let first = f.confirm("first")?;
    let copy = fresh()?;
    let target = copy.path().join("gf2/level.str");
    fs::remove_file(&target).unwrap();
    let source = f.profile.installation.join("gf2/level.str");
    fs::hard_link(&source, &target).unwrap();
    assert!(a.restore(&copy, &f.base, &first.id).is_err());
    let changed = f.candidate("second")?;
    assert!(a.inspect(changed.path(), &f.base, Some(1)).is_err());
    let nested = Archive::open(&f.project, changed.path(), &f.profile)?;
    assert!(nested.prepare(&changed, &f.base).is_err());
    assert!(!changed.path().join("test-builds-v1").exists());
    assert!(Archive::open(&f.project, f.project.root(), &f.profile).is_err());
    #[cfg(unix)]
    {
        fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(&source, &target).unwrap();
        assert!(a.restore(&copy, &f.base, &first.id).is_err());
        let other = tempfile::tempdir().unwrap();
        let link = other.path().join("test-builds-v1");
        std::os::unix::fs::symlink(a.dir.parent().unwrap(), &link).unwrap();
        assert!(Archive::open(&f.project, other.path(), &f.profile).is_err());
    }
    assert_eq!(a.history()?.confirmed, Some(first));
    Ok(())
}

#[test]
fn publication_survives_process_death_at_every_write() -> Result<()> {
    const CHILD: &str = "DOCTOR_TEST_PROFILE_BUILD_FIXTURE";
    if let Some(path) = std::env::var_os(CHILD) {
        let root = PathBuf::from(path);
        let (profile, base, old): (TestProfile, BTreeMap<String, Option<String>>, String) =
            serde_json::from_slice(&fs::read(root.join("input.json")).unwrap()).unwrap();
        let project = Project::open(root.join("project"))?;
        let archive = Archive::open(&project, &root.join("settings"), &profile)?;
        let dir = tempfile::tempdir_in(&root).unwrap();
        mini::write_game(dir.path())?;
        fs::create_dir(dir.path().join("movies")).unwrap();
        fs::write(dir.path().join("movies/intro.vp6"), b"intro").unwrap();
        fs::write(dir.path().join("cmd.txt"), profile.start.cmd_txt()?).unwrap();
        fs::write(dir.path().join("gf2/level.str"), b"new").unwrap();
        assert_eq!(archive.history()?.confirmed.unwrap().id, old);
        fault::arm_from_env();
        let build = archive.prepare(&dir, &base)?;
        archive.launched(&build.id)?;
        archive.confirm(&build.id)?;
        panic!("child should have exited at the requested publication point");
    }
    let f = Fixture::new()?;
    let first = f.confirm("first")?;
    let path = f.root.path();
    fs::write(
        path.join("input.json"),
        serde_json::to_vec(&(&f.profile, &f.base, &first.id)).unwrap(),
    )
    .unwrap();
    for at in 1..=8 {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "play::profiles::restore::tests::publication_survives_process_death_at_every_write",
            ])
            .env(CHILD, path)
            .env(fault::KILL_AT, at.to_string())
            .output()
            .unwrap();
        assert_eq!(
            status.status.code(),
            Some(fault::KILLED),
            "point {at}: {}",
            String::from_utf8_lossy(&status.stdout)
        );
        let dir = fresh()?;
        f.reopen(&f.profile)?.restore(&dir, &f.base, &first.id)?;
        assert_eq!(
            fs::read(dir.path().join("gf2/level.str")).unwrap(),
            b"first"
        );
    }
    f.archive.clear()?;
    assert_eq!(fs::read_dir(&f.archive.dir).unwrap().count(), 1);
    Ok(())
}

#[test]
fn checking_a_file_does_not_count_as_writing_a_build() {
    let task = crate::work::Work::new();
    task.run(|| {
        let data = b"test data";
        let mut buffer = [0; 3];
        let first = super::files::transfer(&data[..], None, &mut buffer).unwrap();
        let checked = task.io_bytes();
        assert_eq!(checked.read, data.len() as u64);
        assert_eq!(checked.checked, checked.read);
        assert_eq!(checked.written, 0);
        let mut target = Vec::new();
        let second = super::files::transfer(&data[..], Some(&mut target), &mut buffer).unwrap();
        assert_eq!(first, second);
        assert_eq!(target, data);
        assert_eq!(task.io_bytes().since(checked).written, data.len() as u64);
    });
}

#[test]
fn checking_room_for_new_payload_keeps_both_previous_slots() -> Result<()> {
    let f = Fixture::new()?;
    assert_eq!(f.archive.remaining_capacity()?, MAX_BYTES);
    assert!(!f.root.path().join("settings").exists());
    let confirmed = f.confirm("confirmed")?;
    f.archive.prepare(&f.candidate("pending")?, &f.base)?;
    let history = f.archive.history()?;
    let used = snapshot(&f.archive.dir);
    let mut changed = f.profile.clone();
    changed.start.windowed = Some(false);
    assert_eq!(
        f.reopen(&changed)?.remaining_capacity()?,
        MAX_BYTES - confirmed.bytes
    );
    let mut requested = None;
    let refused = f
        .archive
        .prepare_checked(&f.candidate("new")?, &f.base, |n| {
            requested = Some(n);
            Err(invalid("no space"))
        });
    assert!(refused.is_err());
    assert_eq!(requested, Some(3 + f.profile.start.cmd_txt()?.len() as u64));
    assert_eq!(history, f.archive.history()?);
    assert_eq!(used, snapshot(&f.archive.dir));
    Ok(())
}

#[test]
fn builds_go_with_a_renamed_profile_and_not_to_one_with_its_old_name() -> Result<()> {
    let f = Fixture::new()?;
    let settings = f.root.path().join("settings");
    let mut list = Profiles::load(&f.project, &settings)?;
    list.add(f.profile.clone());
    list.save()?;
    let build = f.confirm("mine")?;
    let id = f.archive.id().to_owned();
    let mut renamed = f.profile.clone();
    for name in ["Порт", "порт ", "Док"] {
        let mut list = Profiles::load(&f.project, &settings)?;
        list.active_mut().unwrap().name = name.into();
        renamed.name = name.into();
        list.save()?;
        let archive = f.reopen(&renamed)?;
        assert_eq!(archive.id(), id);
        assert_eq!(archive.history()?.confirmed, Some(build.clone()));
        let dir = fresh()?;
        archive.restore(&dir, &f.base, &build.id)?;
        assert_eq!(fs::read(dir.path().join("gf2/level.str")).unwrap(), b"mine");
    }
    // The old name is a new profile with an archive of its own.
    let mut list = Profiles::load(&f.project, &settings)?;
    list.add(f.profile.clone());
    list.save()?;
    let other = f.reopen(&f.profile)?;
    assert_ne!(other.id(), id);
    assert_eq!(other.history()?, History::default());
    let pending = other.prepare(&f.candidate("other")?, &f.base)?;
    assert_eq!(f.reopen(&f.profile)?.history()?.pending, Some(pending));
    assert_eq!(
        f.reopen(&renamed)?.history()?.confirmed,
        Some(build.clone())
    );
    // Options still tell builds apart, renamed or not.
    renamed.start.windowed = Some(false);
    assert_eq!(f.reopen(&renamed)?.history()?, History::default());
    Ok(())
}

#[test]
fn archives_nobody_opens_are_listed_with_their_size_and_removed_one_by_one() -> Result<()> {
    let f = Fixture::new()?;
    let settings = f.root.path().join("settings");
    assert!(stored(&settings)?.is_empty());
    assert!(!settings.exists());
    let owner = |id: &str| -> Result<Owner> {
        let found = stored(&settings)?;
        let one = found.iter().find(|s| s.id == id).unwrap();
        assert!(one.bytes > 0);
        Ok(one.owner.clone())
    };
    let mut list = Profiles::load(&f.project, &settings)?;
    list.add(f.profile.clone());
    list.save()?;
    let build = f.confirm("mine")?;
    let id = f.archive.id().to_owned();
    let project = fs::canonicalize(f.project.root()).unwrap();
    let name = f.profile.name.clone();
    assert_eq!(
        owner(&id)?,
        Owner::Profile {
            name: name.clone(),
            project: project.clone()
        }
    );
    assert!(remove(&settings, &id).is_err());

    // Moved away and back again, the project has its builds.
    let moved = f.root.path().join("moved");
    fs::rename(&project, &moved).unwrap();
    let away = Owner::Away {
        name: name.clone(),
        project: project.clone(),
    };
    assert_eq!(owner(&id)?, away);
    fs::rename(&moved, &project).unwrap();
    assert_eq!(f.archive.history()?.confirmed, Some(build.clone()));

    // A list from before the folder was recorded, and one that is damaged.
    let file = |path: PathBuf| fs::read_dir(path).unwrap().map(|e| e.unwrap().path());
    let saved = file(settings.join("test-profiles-v1"))
        .find(|p| p.extension().is_some_and(|e| e == "json"))
        .unwrap();
    let text = fs::read(&saved).unwrap();
    let mut old: serde_json::Value = serde_json::from_slice(&text).unwrap();
    old.as_object_mut().unwrap().remove("project").unwrap();
    assert!(old.get("archives").is_none(), "nothing was renamed");
    for bytes in [serde_json::to_vec(&old).unwrap(), b"{".to_vec()] {
        fs::write(&saved, bytes).unwrap();
        assert!(matches!(owner(&id)?, Owner::Unknown(_)));
    }
    fs::write(&saved, &text).unwrap();

    // Deleting the profile keeps the builds until they are named.
    let mut list = Profiles::load(&f.project, &settings)?;
    list.remove_active();
    list.save()?;
    assert_eq!(owner(&id)?, Owner::Nobody);
    let dir = settings.join("test-builds-v1").join(&id);
    let foreign = dir.join("notes.txt");
    fs::write(&foreign, b"mine").unwrap();
    assert!(remove(&settings, "nothing").is_err());
    assert!(remove(&settings, &"0".repeat(64)).is_err());
    let error = remove(&settings, &id).unwrap_err().to_string();
    assert!(error.contains("notes.txt"), "{error}");
    assert_eq!(fs::read(&foreign).unwrap(), b"mine");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    fs::remove_file(&foreign).unwrap();
    assert!(stored(&settings)?.is_empty());
    Ok(())
}
