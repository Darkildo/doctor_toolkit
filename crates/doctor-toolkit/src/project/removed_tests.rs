//! Resources of the game the project takes out of their streams.

use super::added_tests::{document, town};
use super::tests::{fixture_of, states};
use super::*;
use crate::resource::lh2::StringTable;
use crate::testing as mini;

fn removals(p: &Project, ws: &Workspace) -> Vec<RemovalState> {
    let status = p.status(ws).unwrap();
    status.removals.iter().map(|r| r.state).collect()
}

fn build(p: &Project, game: &GameInstance, ws: &mut Workspace) -> BuildReport {
    let report = p.build(game, ws, &BuildOptions::default()).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    report
}

/// A removal goes into the manifest by a pull, comes back into the
/// workspace of a checkout by a build, and leaves both when either side
/// takes it back.
#[test]
fn a_removal_is_in_the_sources_and_comes_back_from_them() {
    let dir = tempfile::tempdir().unwrap();
    let game = town(dir.path());
    let root = dir.path().join("mod");
    let mut p = document(&game, &root);
    let mut ws = p.workspace(&game).unwrap();

    // The strings are changed, which makes an entry; the yard's collision
    // has none.
    let stream = game.find_stream(mini::TEXT).unwrap();
    let mut table = StringTable::parse(&ws.current_data(&game, stream, 0).unwrap()).unwrap();
    table.strings[0][0] = "Changed".into();
    ws.set_string_table(&game, stream, 0, &table).unwrap();
    p.export_workspace(&game, &ws, None).unwrap();
    let (id, entry, _) = p.entries().next().unwrap();
    let text = entry.keys[0].clone();
    let yard = game.find_stream(mini::YARD).unwrap();
    let file = game.open_stream(yard).unwrap();
    let hkx = file
        .layout()
        .resources
        .iter()
        .find(|r| r.header.type_id == crate::resource::hkx::TYPE_HKX)
        .unwrap();
    let hkx = ResourceKey::new(mini::YARD, &hkx.header);
    let changed = ws.data(&text).unwrap().unwrap();

    let keys = [text.clone(), hkx.clone()];
    ws.remove_resources(&game, "Remove", &keys).unwrap();
    assert_eq!(removals(&p, &ws), [RemovalState::RemovedInWorkspace; 2]);
    // A build leaves the removal of the workspace and says so.
    let report = build(&p, &game, &mut ws);
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    assert_eq!(ws.removed().len(), 2);

    let pulled = p.pull(&game, &ws, &[]).unwrap();
    let manifests =
        [mini::TEXT, mini::YARD].map(|s| format!("{}/stream.toml", create::stream_dir(s)));
    assert_eq!(pulled.len(), 2);
    assert!(manifests.iter().all(|m| pulled.contains(m)), "{pulled:?}");
    for (manifest, key) in manifests.iter().zip(&keys) {
        let text = std::fs::read_to_string(root.join(manifest)).unwrap();
        assert!(text.contains(&key.to_string()), "{text}");
        assert!(text.starts_with("format = 3"), "{text}");
    }
    assert_eq!(removals(&p, &ws), [RemovalState::Same; 2]);
    let status = p.status(&ws).unwrap();
    assert_eq!(states(&status), [(id.clone(), "not built")]);
    assert_eq!(status.to_build(), 0);
    assert!(root.join(&id).is_file());
    assert!(p.pull(&game, &ws, &[]).unwrap().is_empty());
    assert_eq!(p.changed_keys(&ws).len(), 2);

    // The sources alone, without the cache and the workspace.
    let p = Project::open(&root).unwrap();
    std::fs::remove_file(BuildCache::path(&root)).unwrap();
    let mut fresh = Workspace::for_game(&game, Some(&dir.path().join("fresh"))).unwrap();
    assert_eq!(removals(&p, &fresh), [RemovalState::ToRemove; 2]);
    assert_eq!(p.status(&fresh).unwrap().to_build(), 2);
    assert_eq!(p.unbuilt(&fresh).unwrap().len(), 2);
    let options = BuildOptions {
        dry_run: true,
        ..Default::default()
    };
    let dry = p.build(&game, &mut fresh, &options).unwrap();
    assert_eq!((dry.built.len(), fresh.head()), (2, 0));
    build(&p, &game, &mut fresh);
    assert_eq!((fresh.head(), fresh.removed().len()), (1, 2));
    assert_eq!(p.status(&fresh).unwrap().to_build(), 0);

    // An undo is an edit of the workspace: it stays, and a pull takes the
    // lines out.
    fresh.undo().unwrap();
    assert_eq!(removals(&p, &fresh), [RemovalState::RestoredInWorkspace; 2]);
    let report = build(&p, &game, &mut fresh);
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    assert_eq!(fresh.changes().count(), 0);
    fresh.redo().unwrap();
    build(&p, &game, &mut fresh);

    // The author takes a line out: the resource is back, with the change
    // its file has.
    let manifest = root.join(&manifests[0]);
    let mut without = SourceManifest::read(&manifest).unwrap();
    without.removed.clear();
    without.write(&manifest).unwrap();
    let mut p = Project::open(&root).unwrap();
    assert!(removals(&p, &fresh).contains(&RemovalState::ToRestore));
    let report = build(&p, &game, &mut fresh);
    assert_eq!(report.built.len(), 2, "{report:?}");
    assert_eq!(fresh.data(&text).unwrap().unwrap(), changed);
    assert_eq!(fresh.removed(), std::slice::from_ref(&hkx));
    assert_eq!(p.status(&fresh).unwrap().to_build(), 0);

    // The other comes back in the workspace.
    fresh.revert(&[hkx], "Back").unwrap();
    assert_eq!(p.pull(&game, &fresh, &[]).unwrap(), [manifests[1].clone()]);
    assert!(p.status(&fresh).unwrap().removals.is_empty());
}

/// A removal of the sources and an edit in the workspace: neither is
/// dropped without a word.
#[test]
fn a_removal_of_an_edited_resource_is_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let game = town(dir.path());
    let root = dir.path().join("mod");
    let p = document(&game, &root);
    let mut ws = p.workspace(&game).unwrap();
    let stream = game.find_stream(mini::TEXT).unwrap();
    let mut table = StringTable::parse(&ws.current_data(&game, stream, 0).unwrap()).unwrap();
    table.strings[0][0] = "Changed".into();
    ws.set_string_table(&game, stream, 0, &table).unwrap();
    let key = ws.changes().next().unwrap().key.clone();
    let mut manifest = SourceManifest::new(Some(mini::TEXT.into()));
    manifest.removed.push(key.clone());
    let at = root
        .join(create::stream_dir(mini::TEXT))
        .join("stream.toml");
    manifest.write(&at).unwrap();
    let p = Project::open(p.root()).unwrap();
    let report = build(&p, &game, &mut ws);
    assert_eq!(report.conflicts.len(), 1, "{report:?}");
    assert!(ws.removed().is_empty());
    let options = BuildOptions {
        take_files: true,
        ..Default::default()
    };
    p.build(&game, &mut ws, &options).unwrap();
    assert_eq!(ws.removed(), std::slice::from_ref(&key));

    // Of another stream than the folder's: refused.
    let mut manifest = SourceManifest::new(Some(mini::YARD.into()));
    manifest.removed.push(key);
    manifest.write(&at).unwrap();
    let error = Project::open(p.root()).unwrap_err().to_string();
    assert!(error.contains("not of the stream"), "{error}");
}

/// A resource two streams have, removed from one of them: its file is still
/// built into the other.
#[test]
fn a_shared_file_is_built_into_the_streams_that_keep_the_resource() {
    let level2 = |root: &Path| {
        std::fs::copy(root.join("gf2/level.str"), root.join("gf2/level2.str")).unwrap();
    };
    let (f, _) = fixture_of(Default::default(), level2);
    let (mut p, game) = (f.project.clone(), &f.game);
    let mut ws = p.workspace(game).unwrap();
    let (id, entry, _) = p
        .entries()
        .find(|(_, e, dir)| *dir == SHARED_DIR && e.targets().len() > 1)
        .unwrap();
    let (entry, streams) = (entry.clone(), entry.targets());
    ws.remove_resources(game, "Remove", &streams[0].1).unwrap();
    assert_eq!(states(&p.status(&ws).unwrap()), []);
    p.pull(game, &ws, &[]).unwrap();
    assert_eq!(p.entry(&id).unwrap().0.keys, entry.keys);
    let status = p.status(&ws).unwrap();
    assert_eq!((states(&status), status.to_build()), (vec![], 0));
    // Everything built again: the removed one stays out.
    let options = BuildOptions {
        force: true,
        ..Default::default()
    };
    p.build(game, &mut ws, &options).unwrap();
    assert_eq!(ws.removed().len(), streams[0].1.len());
    assert!(
        streams[1..]
            .iter()
            .flat_map(|(_, keys)| keys)
            .all(|k| ws.change(k).is_none_or(|c| !c.removed))
    );
}
