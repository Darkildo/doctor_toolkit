use super::*;
use doctor_toolkit::{mods::integrity, testing, work::Work, workspace::FileStamp};
use std::fs;
use std::time::{Instant, SystemTime};

struct Fixture {
    _temp: TempDir,
    game: GameInstance,
    inventory: Inventory,
    settings: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Игра");
        testing::write_game(&root).unwrap();
        fs::create_dir(root.join("movies")).unwrap();
        fs::write(root.join("movies/test.vp6"), b"frames").unwrap();
        let game = GameInstance::open(&root).unwrap();
        integrity::save_reference(&game, |_, _| {}).unwrap();
        let settings = temp.path().join("settings");
        fs::create_dir(&settings).unwrap();
        let mut inventory = Inventory::read(&game).unwrap();
        // Exercise only the preparer with the tiny fixture's actual hash.
        // Inventory::reuse itself must reject the unknown program.
        inventory.items.get_mut("godfather2.exe").unwrap().hash =
            Some(FileStamp::of_data(b"MZ fake").sha256);
        Self {
            _temp: temp,
            game,
            inventory,
            settings,
        }
    }

    fn prepare(&self) -> Result<(TempDir, Lease)> {
        self.inventory
            .prepare(Slot::lock(&self.settings, &self.game)?)
    }

    fn clear(&self) -> Result<()> {
        clear(&self.settings, &self.game)
    }
}

#[test]
fn reuse_rewrites_only_changed_files_and_removes_all_old_outputs() {
    let f = Fixture::new();
    assert_eq!(inspect(&f.settings, &f.game).unwrap(), 0);
    assert_eq!(
        f.inventory.reuse_plan(&f.settings, &f.game).unwrap(),
        ReusePlan {
            existing: 0,
            updates: f.inventory.files().count(),
            bytes: f.inventory.size
        }
    );
    let (dir, lease) = f.prepare().unwrap();
    let root = dir.path();
    assert!(f.prepare().is_err());
    assert!(f.inventory.reuse_plan(&f.settings, &f.game).is_err());
    assert!(f.clear().is_err());
    let file = root.join("godfather2.exe");
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let target = root.join("gf2/level.str");
    let mut broken = fs::read(&target).unwrap();
    broken[0] ^= 1;
    fs::write(&target, broken).unwrap();
    // The movie still has its original length and timestamp.
    let movie = root.join("movies/test.vp6");
    let time = fs::metadata(&movie).unwrap().modified().unwrap();
    fs::write(&movie, b"damage").unwrap();
    File::options()
        .write(true)
        .open(&movie)
        .unwrap()
        .set_modified(time)
        .unwrap();
    assert_eq!(fs::metadata(&movie).unwrap().modified().unwrap(), time);
    fs::write(root.join("cmd.txt"), b"-stream stale").unwrap();
    fs::create_dir_all(root.join("_doctor_toolkit/mods/old")).unwrap();
    fs::write(root.join("_doctor_toolkit/mods/old/file"), b"old").unwrap();
    fs::write(root.join("dinput8.dll"), b"not a library").unwrap();
    drop((dir, lease));
    assert!(inspect(&f.settings, &f.game).unwrap() > f.inventory.size);
    assert_eq!(
        f.inventory.reuse_plan(&f.settings, &f.game).unwrap(),
        ReusePlan {
            existing: inspect(&f.settings, &f.game).unwrap(),
            updates: 0,
            bytes: 0
        }
    );
    let (clean, lease) = f.prepare().unwrap();
    let root = clean.path();
    assert_eq!(
        fs::metadata(root.join("godfather2.exe"))
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );
    for (rel, source, _, _) in f.inventory.files() {
        assert_eq!(fs::read(root.join(rel)).unwrap(), fs::read(source).unwrap());
    }
    for stale in ["cmd.txt", "_doctor_toolkit", "dinput8.dll"] {
        assert!(!root.join(stale).exists());
    }
    let missing = fs::metadata(root.join("gf2/level.str")).unwrap().len();
    fs::remove_file(root.join("gf2/level.str")).unwrap();
    drop((clean, lease));
    let plan = f.inventory.reuse_plan(&f.settings, &f.game).unwrap();
    assert_eq!(plan.updates, 1);
    assert_eq!(plan.bytes, missing);
    let cancel = Work::new();
    assert!(cancel.cancel());
    assert!(matches!(cancel.run(|| f.prepare()), Err(Error::Cancelled)));
    assert_eq!(f.inventory.reuse_plan(&f.settings, &f.game).unwrap(), plan);
    let (clean, lease) = f.prepare().unwrap();
    assert!(clean.path().join("gf2/level.str").is_file());
    drop((clean, lease));
    assert_eq!(inspect(&f.settings, &f.game).unwrap(), f.inventory.size);
    f.clear().unwrap();
    assert_eq!(inspect(&f.settings, &f.game).unwrap(), 0);
    assert_eq!(
        fs::read(f.game.root().join("movies/test.vp6")).unwrap(),
        b"frames"
    );
}

#[test]
fn substituted_directory_record_and_links_stop_reuse_and_cleanup() {
    let f = Fixture::new();
    assert!(inspect(f.game.root(), &f.game).is_err());
    assert!(!f.game.root().join("profile-copy-v1.lock").exists());
    let (dir, lease) = f.prepare().unwrap();
    let root = dir.keep();
    drop(lease);
    let saved = f.settings.join("saved");
    fs::rename(&root, &saved).unwrap();
    fs::create_dir(&root).unwrap();
    let personal = root.join("user");
    fs::write(&personal, b"keep").unwrap();
    assert!(f.prepare().is_err());
    assert!(f.clear().is_err());
    assert_eq!(fs::read(&personal).unwrap(), b"keep");
    fs::remove_file(personal).unwrap();
    fs::remove_dir(&root).unwrap();
    fs::rename(saved, &root).unwrap();
    let source = f.game.root().join("godfather2.exe");
    let link = root.join("extra");
    fs::hard_link(&source, &link).unwrap();
    assert!(f.clear().is_err());
    assert!(inspect(&f.settings, &f.game).is_err());
    fs::remove_file(&link).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(f.game.root(), &link).unwrap();
        assert!(f.clear().is_err());
        assert!(f.prepare().is_err());
    }
    assert_eq!(fs::read(&source).unwrap(), b"MZ fake");
    fs::write(f.settings.join("profile-copy-v1.json"), b"{}").unwrap();
    assert!(f.prepare().is_err());
    assert!(f.clear().is_err());
}

#[test]
fn stale_session_prevents_automatic_reuse_and_cancelled_cleanup_preserves_the_copy() {
    let f = Fixture::new();
    let (dir, mut lease) = f.prepare().unwrap();
    lease.set_running(dir.path(), true).unwrap();
    drop((dir, lease));
    assert!(f.prepare().is_err());
    let work = Work::new();
    work.cancel();
    assert!(matches!(work.run(|| f.clear()), Err(Error::Cancelled)));
    assert_eq!(inspect(&f.settings, &f.game).unwrap(), f.inventory.size);
    f.clear().unwrap();
    let (dir, mut lease) = f.prepare().unwrap();
    lease.set_running(dir.path(), true).unwrap();
    lease.set_running(dir.path(), false).unwrap();
    drop((dir, lease));
    assert!(f.prepare().is_ok());
}

#[test]
fn unknown_program_rejected_even_on_cache_hit_and_partial_copies_recover() {
    let mut f = Fixture::new();
    let real = Inventory::read(&f.game).unwrap();
    assert!(real.reuse(&f.game, &f.settings).is_err());
    let (dir, lease) = f.prepare().unwrap();
    fs::write(dir.path().join("godfather2.exe"), b"MZ evil").unwrap();
    drop((dir, lease));
    let (dir, lease) = f.prepare().unwrap();
    assert_eq!(
        fs::read(dir.path().join("godfather2.exe")).unwrap(),
        b"MZ fake"
    );
    drop((dir, lease));
    assert!(real.reuse(&f.game, &f.settings).is_err());
    f.inventory.size = LIMIT + 1;
    assert!(f.inventory.reuse_plan(&f.settings, &f.game).is_err());
    f.clear().unwrap();
}

/// Unlike an actual launch this only touches a disposable cache.
#[test]
#[ignore = "requires DOCTOR_TEST_DIAGNOSTIC_GAME, a reference and temporary disk space"]
fn profile_cache_on_installation() {
    let game =
        GameInstance::open(std::env::var_os("DOCTOR_TEST_DIAGNOSTIC_GAME").unwrap()).unwrap();
    let settings = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let inventory = Inventory::read(&game).unwrap();
    eprintln!(
        "inventory {:?}, {} files, {} bytes",
        start.elapsed(),
        inventory.files().count(),
        inventory.size
    );
    for pass in 0..3 {
        let start = Instant::now();
        let (dir, lease) = inventory.reuse(&game, settings.path()).unwrap();
        eprintln!("pass {pass}, {:?}", start.elapsed());
        if pass == 0 {
            fs::write(dir.path().join("cmd.txt"), b"-stream stale").unwrap();
            let stream = inventory
                .files()
                .find(|(rel, _, _, _)| rel.to_ascii_lowercase().ends_with(".str"))
                .unwrap()
                .0;
            fs::write(dir.path().join(stream), b"broken").unwrap();
        } else {
            assert!(!dir.path().join("cmd.txt").exists());
        }
        drop((dir, lease));
    }
    assert_eq!(inspect(settings.path(), &game).unwrap(), inventory.size);
    clear(settings.path(), &game).unwrap();
}

#[cfg(unix)]
#[test]
fn editor_keeps_lock_through_session_and_releases_it_on_exit() {
    use crate::app::shell_tests::fixture;
    use doctor_toolkit::play::LaunchMethod;
    let mut editor = fixture("profile-cache-exit");
    let f = Fixture::new();
    let (dir, lease) = f.prepare().unwrap();
    let path = dir.path().to_owned();
    // A stub process only. Neither Wine nor a game binary runs in this test.
    let method = LaunchMethod::Wine {
        wine: Some("/bin/true".into()),
        prefix: None,
        dll_overrides: None,
    };
    editor
        .app
        .start_cached(dir, f.game.root().to_owned(), method, lease)
        .unwrap();
    assert!(editor.app.play.launched());
    assert!(f.clear().is_err());
    let start = Instant::now();
    while editor.app.play.launched() {
        assert!(start.elapsed().as_secs() < 5);
        editor.app.poll_session(&editor.ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(path.join("godfather2.exe").is_file());
    assert!(f.prepare().is_ok());
    f.clear().unwrap();
}

#[test]
fn reused_copy_matches_a_clean_build_after_reordering_and_removing_mods() -> Result<()> {
    use doctor_toolkit::{
        mods::{ModInfo, ModManager},
        play::profiles::{Review, TestProfile},
        project::{NewDocument, create_document},
        workspace::Workspace,
    };

    let f = Fixture::new();
    let base = f._temp.path();
    let project = create_document(
        &f.game,
        &base.join("project"),
        &NewDocument {
            name: "Test".into(),
            id: Some("example".into()),
            author: String::new(),
        },
    )?;
    let text = f.game.find_stream(testing::TEXT).unwrap();
    let mut mods = ModManager::open(&f.game)?;
    for id in ["first", "second"] {
        let mut ws = Workspace::for_project(&f.game, &base.join(id))?;
        ws.set_string_table(&f.game, text, 0, &testing::sample_table([id, "No"]))?;
        mods.install_workspace(
            &f.game,
            &ws,
            &ModInfo {
                name: id.into(),
                id: id.into(),
                version: "1.0".into(),
                whole_resources: true,
                ..Default::default()
            },
            None,
        )?;
    }
    drop(mods);

    for order in [
        &["first"][..],
        &["first", "second"],
        &["second", "first"],
        &["second", "first"],
        &["second"],
        &[],
    ] {
        if order.is_empty() {
            ModManager::open(&f.game)?.uninstall("second")?;
        }
        let mut profile = TestProfile {
            story: None,
            name: "Test".into(),
            installation: f.game.root().to_owned(),
            mods: order.iter().map(|s| s.to_string()).collect(),
            start: Default::default(),
        };
        if order.len() == 2 {
            profile.start.windowed = Some(true);
        }
        let review = Review::read(&project, &profile)?;
        let (reused, _lease) = f.prepare()?;
        let clean = f.inventory.write_copy(base)?;
        review.stage(&reused)?;
        review.stage(&clean)?;
        for (rel, _, _, _) in f.inventory.files() {
            let bytes = |dir: &TempDir| fs::read(dir.path().join(rel)).unwrap();
            assert!(bytes(&clean) == bytes(&reused), "{order:?} {rel}");
        }
        let cmd = |dir: &TempDir| fs::read(dir.path().join("cmd.txt")).ok();
        assert_eq!(cmd(&clean), cmd(&reused));
        assert_eq!(cmd(&reused).is_some(), order.len() == 2);
        let staged = GameInstance::open(reused.path())?;
        let winner = order.last().copied().unwrap_or("Yes");
        assert_eq!(
            staged
                .open_stream(staged.find_stream(testing::TEXT).unwrap())?
                .resource_data(0)?,
            testing::sample_table([winner, "No"]).to_bytes()?
        );
    }
    f.clear()?;
    assert_eq!(
        f.game.open_stream(text)?.resource_data(0)?,
        testing::sample_table(["Yes", "No"]).to_bytes()?
    );
    Ok(())
}

#[test]
fn measurements_separate_initial_writes_from_verified_reuse() {
    let f = Fixture::new();
    let task = Work::new();
    let dir = task.run(|| f.inventory.write_copy(f._temp.path())).unwrap();
    let bytes = task.io_bytes();
    assert_eq!(bytes.read, f.inventory.size);
    assert_eq!(bytes.written, f.inventory.size);
    assert_eq!(
        bytes.checked,
        f.inventory
            .files()
            .filter(|(_, _, _, sha)| sha.is_some())
            .map(|(_, _, size, _)| size)
            .sum::<u64>()
    );
    drop(dir);

    drop(f.prepare().unwrap());
    drop(task.run(|| f.prepare()).unwrap());
    let repeat = task.io_bytes().since(bytes);
    assert!(repeat.read >= f.inventory.size);
    assert!(repeat.checked >= f.inventory.size);
    assert_eq!(repeat.written, 0);
}

fn record(f: &Fixture) -> serde_json::Value {
    serde_json::from_slice(&fs::read(f.settings.join("profile-copy-v1.json")).unwrap()).unwrap()
}

fn write_record(f: &Fixture, record: &serde_json::Value) {
    fs::write(
        f.settings.join("profile-copy-v1.json"),
        serde_json::to_vec(record).unwrap(),
    )
    .unwrap();
}

/// The number of a disk may differ after a restart: records written before
/// it have the old one.
#[cfg(unix)]
#[test]
fn another_device_number_keeps_the_copy_usable_and_removable() {
    let f = Fixture::new();
    drop(f.prepare().unwrap());
    let mut saved = record(&f);
    for id in ["parent", "game"] {
        let volume = saved[id]["volume"].as_u64().unwrap();
        saved[id]["volume"] = (volume + 6).into();
    }
    assert!(saved.get("next").is_none());
    write_record(&f, &saved);
    assert_eq!(inspect(&f.settings, &f.game).unwrap(), f.inventory.size);
    let plan = f.inventory.reuse_plan(&f.settings, &f.game).unwrap();
    assert_eq!(plan.updates, 0);
    // A missing file is put back: the check of its folder uses the number
    // of now as well.
    let (dir, lease) = f.prepare().unwrap();
    fs::remove_file(dir.path().join("gf2/level.str")).unwrap();
    drop((dir, lease));
    write_record(&f, &{
        let mut again = record(&f);
        again["game"]["volume"] = 1.into();
        again
    });
    let (dir, lease) = f.prepare().unwrap();
    assert!(dir.path().join("gf2/level.str").is_file());
    drop((dir, lease));
    // Another directory with the same names is still refused.
    let mut other = record(&f);
    other["game"]["index"] = 1.into();
    write_record(&f, &other);
    assert!(inspect(&f.settings, &f.game).is_err());
    assert!(f.clear().is_err());
}

/// A crash between making the new folder and moving the game into it.
#[test]
fn an_interrupted_move_is_finished_and_never_takes_a_foreign_folder() {
    let f = Fixture::new();
    let (dir, lease) = f.prepare().unwrap();
    let root = dir.path().to_owned();
    drop((dir, lease));
    let next = root.with_file_name("game-0123456789abcdef");
    fs::create_dir(&next).unwrap();
    // Not in the record: whose it is, is not known.
    assert!(f.prepare().is_err());
    assert!(f.clear().is_err());
    assert!(next.is_dir());
    let mut saved = record(&f);
    saved["next"] = "game-0123456789abcdef".into();
    write_record(&f, &saved);
    // Something was put into it.
    fs::write(next.join("mine"), b"keep").unwrap();
    assert!(f.prepare().is_err());
    assert!(f.clear().is_err());
    assert_eq!(fs::read(next.join("mine")).unwrap(), b"keep");
    fs::remove_file(next.join("mine")).unwrap();
    assert_eq!(inspect(&f.settings, &f.game).unwrap(), f.inventory.size);
    let (dir, lease) = f.prepare().unwrap();
    assert!(!next.exists() && !root.exists());
    assert!(record(&f).get("next").is_none());
    let root = dir.path().to_owned();
    drop((dir, lease));
    // The same before the move and after it, with the record not updated.
    let mut saved = record(&f);
    saved["next"] = root.file_name().unwrap().to_str().unwrap().into();
    write_record(&f, &saved);
    drop(f.prepare().unwrap());
    let mut saved = record(&f);
    saved["next"] = "game-0123456789abcdef".into();
    write_record(&f, &saved);
    fs::create_dir(&next).unwrap();
    f.clear().unwrap();
    assert!(!root.parent().unwrap().exists());
}

#[test]
fn forgetting_a_record_deletes_nothing_and_names_the_folder() {
    let f = Fixture::new();
    assert_eq!(forget(&f.settings, &f.game).unwrap(), None);
    let (dir, lease) = f.prepare().unwrap();
    let root = dir.path().to_owned();
    assert!(forget(&f.settings, &f.game).is_err(), "it is in use");
    drop((dir, lease));
    assert!(
        forget(&f.settings, &f.game).is_err(),
        "a good copy is removed"
    );
    let mut saved = record(&f);
    saved["game"]["index"] = 1.into();
    write_record(&f, &saved);
    assert!(f.prepare().is_err());
    let left = forget(&f.settings, &f.game).unwrap().unwrap();
    assert_eq!(left, root.parent().unwrap());
    assert!(root.join("godfather2.exe").is_file());
    assert_eq!(
        fs::read(left.join("owner")).unwrap(),
        left.file_name().unwrap().as_encoded_bytes()
    );
    let aside = f.settings.join("profile-copy-v1.forgotten-1.json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(aside).unwrap()).unwrap(),
        saved
    );
    // A new copy beside it; a record that cannot be read names the folder
    // of the settings.
    let (dir, lease) = f.prepare().unwrap();
    assert_ne!(dir.path().parent(), root.parent());
    drop((dir, lease));
    fs::write(f.settings.join("profile-copy-v1.json"), b"{").unwrap();
    assert_eq!(
        forget(&f.settings, &f.game).unwrap().unwrap(),
        f.settings.clone()
    );
    assert!(
        f.settings
            .join("profile-copy-v1.forgotten-2.json")
            .is_file()
    );
    assert!(root.join("godfather2.exe").is_file());
}

#[test]
fn media_is_compared_to_the_last_byte_but_sha256_is_never_split() {
    use std::io::{Seek, SeekFrom, Write};
    let mut f = Fixture::new();
    let path = "movies/test.vp6";
    let size = MEDIA_PART + 7;
    let item = f.inventory.items.get_mut(path).unwrap();
    let source = fs::OpenOptions::new().write(true).open(&item.path).unwrap();
    source.set_len(size).unwrap();
    item.modified = source.metadata().unwrap().modified().unwrap();
    drop(source);
    f.inventory.size += size - item.size;
    item.size = size;
    assert_eq!(
        item.parts().map(|p| (p.start, p.len)).collect::<Vec<_>>(),
        [(0, MEDIA_PART), (MEDIA_PART, 7)]
    );
    item.hash = Some(String::new());
    assert_eq!(item.parts().next().unwrap().len, size);
    item.hash = None;
    let (dir, lease) = f.prepare().unwrap();
    let mut changed = fs::OpenOptions::new()
        .write(true)
        .open(dir.path().join(path))
        .unwrap();
    changed.seek(SeekFrom::End(-1)).unwrap();
    changed.write_all(&[1]).unwrap();
    drop((changed, dir, lease));
    let (dir, _lease) = f.prepare().unwrap();
    let mut copy = File::open(dir.path().join(path)).unwrap();
    copy.seek(SeekFrom::End(-1)).unwrap();
    let mut last = [1];
    copy.read_exact(&mut last).unwrap();
    assert_eq!(last, [0]);
}
