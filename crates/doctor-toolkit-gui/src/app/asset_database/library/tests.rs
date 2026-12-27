use std::fs;

use super::*;
use crate::app::shell_tests::{fixture, frame, seen};
use doctor_toolkit::testing as mini;
use doctor_toolkit::workspace::ResourceKey;

#[test]
fn two_projects_compare_inspect_and_collect_one_version_without_rebinding() {
    let mut f = fixture("asset-library-ui");
    let game = f.game_dir();
    let source = fs::read(game.join("gf2/level.str")).unwrap();
    let other = f.base.join("other-game");
    mini::write_game(&other).unwrap();
    fs::copy(
        other.join("gf2/text/abcd.str"),
        other.join("gf2/text/extra.str"),
    )
    .unwrap();
    let dir = f.base.join("Библиотека тест");
    let draft = f.type_in_tab("pending");
    f.app.asset_database.open = true;
    f.app.asset_database.library.visible = true;

    for (name, source, folder, parent) in [
        (
            "v1",
            game.clone(),
            Some("Библиотека тест".into()),
            f.base.clone(),
        ),
        ("v2", other.clone(), None, dir.clone()),
    ] {
        f.app.run_database_action(
            Request::Import(Import {
                source,
                parent,
                folder,
                name: name.into(),
            })
            .action(),
        );
        assert!(f.app.asset_database.error.is_none(), "{}", f.app.status);
    }
    f.app
        .run_database_action(Request::Verify(dir.clone()).action());
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(!seen(&output, tr("asset_library.compare")).is_empty());
    let list = f.app.asset_database.library.list.as_ref().unwrap();
    let versions = list.versions.clone();
    assert_eq!(versions.len(), 2);
    let mut known = Vec::new();
    for version in &versions {
        f.app
            .run_database_action(Request::Browse(version.clone(), None).action());
        let snapshot = f.app.asset_database.snapshot.as_ref().unwrap();
        let root = f.base.join(format!("project-{}", version.name));
        f.app
            .run_database_action(Action::CreateProject(snapshot.game.clone(), root.clone()));
        f.app
            .run_database_action(Request::Browse(version.clone(), Some(root.clone())).action());
        assert_eq!(
            f.app
                .asset_database
                .snapshot
                .as_ref()
                .unwrap()
                .project
                .as_ref()
                .unwrap()
                .root(),
            root
        );
        known.push(root);
    }
    assert!(
        Request::Browse(versions[1].clone(), Some(known[0].clone()))
            .perform(&known)
            .is_err()
    );
    f.app.asset_database.snapshot = None;
    f.app.asset_database.library.visible = true;
    f.app
        .run_database_action(Request::Compare([versions[0].clone(), versions[1].clone()]).action());
    assert!(
        f.app.asset_database.library.comparison.is_some(),
        "{}",
        f.app.status
    );
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(!seen(&output, tr("asset_library.inspect")).is_empty());
    let key: ResourceKey = "gf2/text/extra:lh2:00000002".parse().unwrap();
    f.app
        .run_database_action(Action::Inspect(Box::new((versions[1].clone(), key))));
    assert!(f.app.unique_assets.is_some(), "{}", f.app.status);
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(!seen(&output, &trf("asset_library.version", &[("name", &"v2")])).is_empty());
    assert!(f.unsaved(draft));
    assert_eq!(f.app.game.as_ref().unwrap().root(), game);
    let drop = vec!["v2".to_owned()];
    let busy = Review::read(dir.clone(), &versions, &drop, &known).unwrap();
    assert!(busy.apply(&known).is_err());
    f.app.unique_assets = None;
    f.app.asset_database.library.comparison = None;
    let mut review = Review::read(dir.clone(), &versions, &drop, &known).unwrap();
    assert!(review.apply(&[]).is_err()); // project list changed since preview
    review.available = 0;
    assert!(review.apply(&known).is_err());
    assert_eq!(storage::overview(&dir).unwrap().0.len(), 2);

    f.app
        .run_database_action(Request::Preview(dir.clone(), versions, drop).action());
    let preview = f.app.asset_database.library.review.clone().unwrap();
    assert_eq!(preview.projects, vec![known[1].clone()]);
    assert!(!f.app.asset_database.library.confirm);
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(!seen(&output, tr("asset_library.apply")).is_empty());
    f.app.run_database_action(Request::Apply(preview).action());
    assert!(f.app.asset_database.error.is_none(), "{}", f.app.status);
    let list = List::read(dir).unwrap();
    assert_eq!(list.versions.len(), 1);
    let retained = list.versions[0].open().unwrap();
    retained.verify().unwrap();
    for file in retained.files() {
        assert_eq!(
            retained.read(&file.rel_path).unwrap(),
            fs::read(game.join(&file.rel_path)).unwrap()
        );
    }
    assert_eq!(fs::read(game.join("gf2/level.str")).unwrap(), source);
    assert_eq!(fs::read(other.join("gf2/level.str")).unwrap(), source);
    assert!(Project::open(&known[0]).unwrap().game(None).is_ok());
    assert!(Project::open(&known[1]).unwrap().game(None).is_err());
    assert!(f.unsaved(draft));
}

#[test]
fn transfer_preview_opens_a_new_copy_without_switching_the_editor() {
    let mut f = fixture("asset-transfer");
    let game = f.game_dir();
    let dir = f.base.join("Библиотека");
    storage::create(&dir, "base", &GameInstance::open(&game).unwrap()).unwrap();
    let other = f.base.join("other-game");
    mini::write_game(&other).unwrap();
    mini::write_extra_streams(&other).unwrap();
    storage::add(&dir, "unified", &GameInstance::open(other).unwrap()).unwrap();
    let (versions, _) = storage::overview(&dir).unwrap();
    let base = GameInstance::from_database(versions[0].open().unwrap());
    let root = f.base.join("from");
    let project = create_document(
        &base,
        &root,
        &NewDocument {
            name: "Source".into(),
            id: None,
            author: String::new(),
        },
    )
    .unwrap();
    project
        .workspace(&base)
        .unwrap()
        .set_string_table(
            &base,
            base.find_stream(mini::TEXT).unwrap(),
            0,
            &mini::sample_table(["Edited", "No"]),
        )
        .unwrap();
    let draft = f.type_in_tab("pending");
    f.app.asset_database.open = true;
    f.app.asset_database.library.visible = true;
    f.app
        .run_database_action(Request::PlanTransfer(versions[1].clone(), root.clone()).action());
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(
        !seen(&output, tr("migration.skip")).is_empty(),
        "{}",
        f.app.status
    );
    let migration = f.app.asset_database.library.migration.clone().unwrap();
    let out = f.base.join("result");
    f.app
        .run_database_action(Request::CheckTransfer(migration, out.clone()).action());
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(
        !seen(&output, tr("migration.files")).is_empty(),
        "{}",
        f.app.status
    );
    assert!(!out.exists());
    let migration = f.app.asset_database.library.migration.clone().unwrap();
    f.app
        .run_database_action(Request::Transfer(migration, out.clone()).action());
    assert!(f.app.asset_database.error.is_none(), "{}", f.app.status);
    assert!(f.app.asset_database.library.migration.is_none());
    let active = f.app.asset_database.snapshot.as_ref().unwrap();
    assert!(crate::app::document::same_folder(
        active.project.as_ref().unwrap().root(),
        &out
    ));
    assert_eq!(
        active.game.database().unwrap().snapshot_sha256(),
        versions[1].fingerprint
    );
    assert!(f.unsaved(draft));
    assert_eq!(f.app.game.as_ref().unwrap().root(), game);
    assert!(Project::open(root).unwrap().game(None).is_ok());
}

#[test]
fn library_statistics_leave_no_readers_and_refuse_changed_lists() {
    let mut f = fixture("library-statistics");
    let game = f.app.game.clone().unwrap();
    let dir = f.base.join("shared");
    storage::create(&dir, "first", &game).unwrap();
    let stale = storage::overview(&dir).unwrap().0;
    storage::add(&dir, "second", &game).unwrap();
    assert!(
        Request::Statistics(dir.clone(), stale)
            .perform(&[])
            .is_err()
    );
    let versions = storage::overview(&dir).unwrap().0;
    f.app.asset_database.open = true;
    f.app.asset_database.library.visible = true;
    f.app
        .run_database_action(Request::Statistics(dir.clone(), versions).action());
    f.wait();
    assert!(f.app.asset_database.library.statistics.is_some());
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(!seen(&output, tr("library_stats.title")).is_empty());
    storage::check_idle(&dir).unwrap();
}

#[test]
fn transfer_with_only_additions_shows_review_without_selecting_a_replacement() {
    use doctor_toolkit::workspace::{NewResourceEdit, StorageChoice};
    let mut f = fixture("asset-transfer-structure");
    let dir = f.base.join("versions");
    storage::create(&dir, "base", &GameInstance::open(f.game_dir()).unwrap()).unwrap();
    let other = f.base.join("other-game");
    mini::write_game(&other).unwrap();
    mini::write_extra_streams(&other).unwrap();
    storage::add(&dir, "unified", &GameInstance::open(other).unwrap()).unwrap();
    let (versions, _) = storage::overview(&dir).unwrap();
    let base = GameInstance::from_database(versions[0].open().unwrap());
    let root = f.base.join("from");
    let project = create_document(
        &base,
        &root,
        &NewDocument {
            name: "Extra text".into(),
            ..Default::default()
        },
    )
    .unwrap();
    project
        .workspace(&base)
        .unwrap()
        .add_resources(
            &base,
            "added",
            &[NewResourceEdit {
                stream: mini::TEXT.into(),
                header: {
                    let mut h = base
                        .open_stream(base.find_stream(mini::TEXT).unwrap())
                        .unwrap()
                        .layout()
                        .resources[0]
                        .header;
                    h.ids = [84; 4];
                    h
                },
                data: mini::sample_table(["two", "words"]).to_bytes().unwrap(),
                storage: StorageChoice::Keep,
                before: None,
            }],
        )
        .unwrap();
    f.app.asset_database.open = true;
    f.app.asset_database.library.visible = true;
    f.app
        .run_database_action(Request::PlanTransfer(versions[1].clone(), root).action());
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(
        !seen(&output, tr("migration.accept")).is_empty(),
        "{}",
        f.app.status
    );
    assert!(seen(&output, tr("migration.skip")).is_empty());
}

/// A cleanup killed between its two renames leaves no library, only the
/// previous generation under another name: that is what the user picks.
#[test]
fn a_library_moved_aside_is_put_back_and_leftovers_are_removed_from_the_window() {
    let mut f = fixture("asset-library-recovery");
    let game = GameInstance::open(f.game_dir()).unwrap();
    let dir = f.base.join("library");
    storage::create(&dir, "v1", &game).unwrap();
    let aside = f.base.join("library.before-gc");
    fs::rename(&dir, &aside).unwrap();
    f.app.asset_database.open = true;
    f.app.asset_database.library.visible = true;

    f.app
        .run_database_action(Request::Scan(aside.clone()).action());
    let panel = &f.app.asset_database.library;
    assert!(panel.leftovers.is_some(), "{}", f.app.status);
    assert!(!dir.exists(), "only after the button");
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(!seen(&output, tr("library_recovery.apply")).is_empty());
    f.app
        .run_database_action(Request::Recover(dir.clone()).action());
    let panel = &f.app.asset_database.library;
    assert!(panel.leftovers.is_none(), "{}", f.app.status);
    assert_eq!(panel.list.as_ref().unwrap().versions.len(), 1);
    assert!(dir.exists() && !aside.exists());

    // The same generation left beside a whole library is superfluous.
    fs::create_dir(&aside).unwrap();
    for entry in walk(&dir) {
        let to = aside.join(entry.strip_prefix(&dir).unwrap());
        match entry.is_dir() {
            true => fs::create_dir(&to).unwrap(),
            false => drop(fs::copy(&entry, &to).unwrap()),
        }
    }
    f.app
        .run_database_action(Request::Scan(dir.clone()).action());
    let list = f.app.asset_database.library.list.as_ref().unwrap();
    assert_eq!(list.left.0, 1);
    f.frame();
    let output = frame(&f.ctx, &mut f.app, vec![]);
    assert!(!seen(&output, tr("library_recovery.show")).is_empty());
    f.app
        .run_database_action(Request::Recover(dir.clone()).action());
    let list = f.app.asset_database.library.list.as_ref().unwrap();
    assert_eq!(list.left, (0, 0), "{}", f.app.status);
    assert!(dir.exists() && !aside.exists());
}

/// Folders before what is in them.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        found.push(path.clone());
        if path.is_dir() {
            found.extend(walk(&path));
        }
    }
    found
}
