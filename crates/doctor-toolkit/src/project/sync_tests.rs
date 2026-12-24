//! Files and workspace that both change: what a build and a pull keep, what
//! they refuse, and what is left when they fail.

use std::path::Path;
use std::time::{Duration, SystemTime};

use super::tests::{entry_of, fixture, fixture_of, states};
use super::*;
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::SimGroup;
use crate::testing;
use crate::workspace::StorageChoice;

fn build(p: &Project, game: &GameInstance, ws: &mut Workspace) -> BuildReport {
    p.build(game, ws, &BuildOptions::default()).unwrap()
}

/// Writes `text` as the first string of the file of the string table.
fn edit_file(p: &Project, text: &str) -> String {
    let (id, _) = entry_of(p, "lh2", "text");
    let path = p.root().join(&id);
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["entries"][0]["text"] = text.into();
    std::fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    id
}

/// Records `text` as the second string of the table in the workspace.
fn edit_workspace(game: &GameInstance, ws: &mut Workspace, text: &str) {
    let stream = game.find_stream(testing::TEXT).unwrap();
    let mut table = StringTable::parse(&ws.current_data(game, stream, 0).unwrap()).unwrap();
    table.strings[0][1] = text.into();
    ws.set_string_table(game, stream, 0, &table).unwrap();
}

fn strings_of(p: &Project, game: &GameInstance, ws: &Workspace) -> Vec<String> {
    let key = entry_of(p, "lh2", "text").1.keys[0].clone();
    let stream = game.find_stream(&key.stream).unwrap();
    StringTable::parse(&ws.current_data(game, stream, 0).unwrap())
        .unwrap()
        .strings[0]
        .clone()
}

/// A06-04: a build dropped an edit of the workspace, a pull a change of the
/// file, without a word.
#[test]
fn a_build_and_a_pull_drop_neither_side() {
    let f = fixture(Default::default());
    let (mut p, game) = (f.project.clone(), &f.game);
    let mut ws = p.workspace(game).unwrap();
    edit_file(&p, "Oui");
    build(&p, game, &mut ws);
    let before = strings_of(&p, game, &ws);

    // Only the workspace changed: a build leaves the edit.
    edit_workspace(game, &mut ws, "Edited");
    let status = p.status(&ws).unwrap();
    assert_eq!(status.to_build(), 0);
    for force in [false, true] {
        let options = BuildOptions {
            force,
            ..Default::default()
        };
        let report = p.build(game, &mut ws, &options).unwrap();
        assert!(
            report.warnings.iter().any(|w| w.contains("the edit stays")),
            "{report:?}"
        );
        assert_eq!(strings_of(&p, game, &ws)[1], "Edited");
    }

    // Both changed: neither goes without being told to.
    let id = edit_file(&p, "Non");
    let status = p.status(&ws).unwrap();
    assert_eq!(states(&status), [(id.clone(), "conflict")]);
    assert_eq!(status.to_build(), 0);
    let report = build(&p, game, &mut ws);
    assert!(report.built.is_empty() && report.seq.is_none());
    assert_eq!(report.conflicts.len(), 1);
    assert!(report.conflicts[0].contains("--take-workspace"));
    assert_eq!(strings_of(&p, game, &ws), ["Oui", "Edited"]);
    let file = std::fs::read(p.root().join(&id)).unwrap();
    assert!(p.pull(game, &ws, &[]).is_err());
    let report = p.pull_with(game, &ws, &PullOptions::default()).unwrap();
    assert!(report.pulled.is_empty() && report.conflicts.len() == 1);
    assert_eq!(std::fs::read(p.root().join(&id)).unwrap(), file);

    // The file, when asked; an undo brings the edit back.
    let take = BuildOptions {
        take_files: true,
        ..Default::default()
    };
    let report = p.build(game, &mut ws, &take).unwrap();
    assert!(report.conflicts.is_empty() && report.built.len() == 1);
    assert_eq!(
        strings_of(&p, game, &ws),
        ["Non".to_owned(), before[1].clone()]
    );
    ws.undo().unwrap();
    assert_eq!(strings_of(&p, game, &ws), ["Oui", "Edited"]);

    // The workspace, when asked.
    edit_file(&p, "Forse");
    let options = PullOptions {
        take_workspace: true,
        ..Default::default()
    };
    let report = p.pull_with(game, &ws, &options).unwrap();
    assert_eq!(report.pulled, [id]);
    assert!(states(&p.status(&ws).unwrap()).is_empty());
    assert_eq!(strings_of(&p, game, &ws), ["Oui", "Edited"]);
}

/// What an earlier build made is no edit of somebody: after an undo the
/// files build again, also when they changed.
#[test]
fn an_undone_build_is_no_conflict() {
    let f = fixture(Default::default());
    let (p, game) = (&f.project, &f.game);
    let mut ws = p.workspace(game).unwrap();
    edit_file(p, "One");
    build(p, game, &mut ws);
    edit_file(p, "Two");
    build(p, game, &mut ws);
    ws.undo().unwrap();
    assert_eq!(strings_of(p, game, &ws)[0], "One");
    assert_eq!(p.status(&ws).unwrap().to_build(), 1);
    edit_file(p, "Three");
    let report = build(p, game, &mut ws);
    assert!(report.conflicts.is_empty(), "{:?}", report.conflicts);
    assert_eq!(strings_of(p, game, &ws)[0], "Three");
    // Nor without the build cache, which may be deleted.
    std::fs::remove_file(p.root().join(".doctor/build.json")).unwrap();
    edit_file(p, "Four");
    build(p, game, &mut ws);
    assert_eq!(strings_of(p, game, &ws)[0], "Four");
    // An edit is one also then.
    std::fs::remove_file(p.root().join(".doctor/build.json")).unwrap();
    edit_workspace(game, &mut ws, "Edited");
    assert_eq!(build(p, game, &mut ws).conflicts.len(), 1);
}

/// A06-06, A06-08: a picture put back was encoded again, so the texture
/// stayed changed.
#[test]
fn original_files_give_the_original_resources() {
    let f = fixture(Default::default());
    let (p, game) = (&f.project, &f.game);
    let mut ws = p.workspace(game).unwrap();
    let (texture, _) = entry_of(p, "tg4h", "level");
    let (model, _) = entry_of(p, "mesh", "level");
    let (strings, _) = entry_of(p, "lh2", "text");
    let ids = [texture, model, strings];
    let originals: Vec<Vec<u8>> = ids
        .iter()
        .map(|id| std::fs::read(p.root().join(id)).unwrap())
        .collect();
    let (w, h, mut rgba) = crate::resource::pixels::decode_png(&originals[0]).unwrap();
    rgba.iter_mut().step_by(4).for_each(|c| *c = 255 - *c);
    let png = crate::resource::pixels::encode_png(w, h, &rgba).unwrap();
    std::fs::write(p.root().join(&ids[0]), png).unwrap();
    let glb = testing::triangle_glb(3.0, testing::MATERIAL_NAME, false);
    std::fs::write(p.root().join(&ids[1]), glb).unwrap();
    edit_file(p, "Oui");
    let report = build(p, game, &mut ws);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(ws.changes().count() >= 3);

    for (id, bytes) in ids.iter().zip(&originals) {
        std::fs::write(p.root().join(id), bytes).unwrap();
    }
    build(p, game, &mut ws);
    let left: Vec<String> = ws.changes().map(|c| c.key.to_string()).collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(states(&p.status(&ws).unwrap()).is_empty());
}

/// Moves the object `guid` of the group of the level in the workspace.
fn move_object(p: &Project, game: &GameInstance, ws: &mut Workspace, object: usize, x: f32) {
    let key = entry_of(p, "simgroup", "yard").1.keys[0].clone();
    let stream = game.find_stream(&key.stream).unwrap();
    let index = key
        .find_in(game.open_stream(stream).unwrap().layout())
        .unwrap();
    let mut group = SimGroup::parse(&ws.current_data(game, stream, index).unwrap()).unwrap();
    let mut m = group.transform(&group.objects[object]).unwrap();
    m[3][0] = x;
    group.set_transform(object, m).unwrap();
    ws.set_resource(game, stream, index, group.encode(), "Move")
        .unwrap();
}

fn group_of(p: &Project, ws: &Workspace) -> SimGroup {
    let key = entry_of(p, "simgroup", "yard").1.keys[0].clone();
    SimGroup::parse(&ws.data(&key).unwrap().unwrap()).unwrap()
}

fn write_patch(p: &Project, text: &str) -> std::path::PathBuf {
    let (id, entry) = entry_of(p, "simgroup", "yard");
    let path = p
        .root()
        .join(Project::patch_path(p.entry(&id).unwrap().1, entry).unwrap());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

/// A06-02: a pull wrote the object of `[[new]]` into the file, and the next
/// build added a second one.
#[test]
fn a_pull_does_not_double_the_objects_of_a_patch() {
    let (f, _) = fixture_of(Default::default(), |game| {
        testing::write_town(game).unwrap()
    });
    let (mut p, game) = (f.project.clone(), &f.game);
    let mut ws = p.workspace(game).unwrap();
    let patch = write_patch(
        &p,
        &format!(
            "[[new]]\nname = \"doctor_box\"\ncopy = \"{}\"\nposition = [5, 0, 0]\n",
            "3132333435363738444f43544f52544b"
        ),
    );
    build(&p, game, &mut ws);
    assert_eq!(group_of(&p, &ws).objects.len(), 2);

    // Another object was moved: the patch still gives its own.
    move_object(&p, game, &mut ws, 0, 42.0);
    assert_eq!(p.pull(game, &ws, &[]).unwrap().len(), 1);
    assert!(patch.exists());
    let p2 = Project::open(p.root()).unwrap();
    assert_eq!(p2.status(&ws).unwrap().to_build(), 0);
    let force = BuildOptions {
        force: true,
        take_files: true,
        ..Default::default()
    };
    p2.build(game, &mut ws, &force).unwrap();
    let group = group_of(&p, &ws);
    assert_eq!(group.objects.len(), 2);
    assert_eq!(group.transform(&group.objects[0]).unwrap()[3][0], 42.0);
    assert_eq!(group.transform(&group.objects[1]).unwrap()[3][0], 5.0);

    // The new object itself was moved: the file has the result, and the
    // patch, which would move it back, is put aside.
    move_object(&p, game, &mut ws, 1, 7.0);
    let report = p.pull_with(game, &ws, &PullOptions::default()).unwrap();
    assert!(report.notes[0].contains("no longer applied"), "{report:?}");
    assert!(!patch.exists());
    assert!(patch.with_extension("toml.merged").exists());
    let p2 = Project::open(p.root()).unwrap();
    let status = p2.status(&ws).unwrap();
    assert_eq!(status.to_build(), 0);
    assert!(status.warnings.is_empty(), "{:?}", status.warnings);
    p2.build(game, &mut ws, &force).unwrap();
    let group = group_of(&p, &ws);
    assert_eq!(group.objects.len(), 2);
    assert_eq!(group.transform(&group.objects[1]).unwrap()[3][0], 7.0);

    // A file an older version pulled has the object, and the patch is there
    // still: it changes the object and adds none.
    std::fs::rename(patch.with_extension("toml.merged"), &patch).unwrap();
    let report = p2.build(game, &mut ws, &force).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(group_of(&p, &ws).objects.len(), 2);
}

/// A06-03: an entry that failed left the files of the ones before it
/// written and the manifests as they were.
#[test]
fn a_pull_that_fails_writes_nothing() {
    let f = fixture(Default::default());
    let (mut p, game) = (f.project.clone(), &f.game);
    let mut ws = p.workspace(game).unwrap();
    // A table in the same folder as the model, before it.
    let place = |key: &ResourceKey| {
        let stream = game.find_stream(&key.stream).unwrap();
        let file = game.open_stream(stream).unwrap();
        (stream, key.find_in(file.layout()).unwrap())
    };
    let (stream, index) = place(&entry_of(&p, "lh2", "level").1.keys[0]);
    let mut table = StringTable::parse(&ws.current_data(game, stream, index).unwrap()).unwrap();
    table.strings[0][0] = "Edited".into();
    ws.set_string_table(game, stream, index, &table).unwrap();
    // A model is not taken back without the index.
    let (stream, index) = place(&entry_of(&p, "mesh", "level").1.keys[0]);
    let mut data = ws.current_data(game, stream, index).unwrap();
    let last = data.len() - 1;
    data[last] ^= 1;
    ws.set_resource(game, stream, index, data, "Edit the mesh")
        .unwrap();
    let before = snapshot(p.root());
    let error = p.pull(game, &ws, &[]).unwrap_err().to_string();
    assert!(error.contains("models are not taken back"), "{error}");
    assert_eq!(snapshot(p.root()), before);
    let report = p.pull_with(game, &ws, &PullOptions::default()).unwrap();
    assert_eq!((report.pulled.len(), report.errors.len()), (1, 1));
    let left = states(&Project::open(p.root()).unwrap().status(&ws).unwrap());
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].0.contains("/mesh/"));
}

/// The sources: every file but the cache.
fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    collect_files(&root.join(SOURCE_DIR), SOURCE_DIR, &mut files).unwrap();
    files.sort();
    files
        .into_iter()
        .map(|f| {
            let bytes = std::fs::read(root.join(&f)).unwrap();
            (f, bytes)
        })
        .collect()
}

/// A06-14, W11: `storage` in a manifest was no input of the build, and a
/// texture ignored it.
#[test]
fn a_change_of_the_storage_is_built() {
    let f = fixture(Default::default());
    let game = &f.game;
    let mut ws = f.project.workspace(game).unwrap();
    let ids: Vec<String> = ["tg4h", "mesh", "material"]
        .iter()
        .map(|t| entry_of(&f.project, t, "level").0)
        .collect();
    for storage in [StorageChoice::Refpack, StorageChoice::Raw] {
        let path = f.project.root().join("src/gf2/level.str/stream.toml");
        let mut manifest = SourceManifest::read(&path).unwrap();
        for entry in &mut manifest.resources {
            if ids.iter().any(|id| id.ends_with(&entry.files[0])) {
                entry.storage = vec![storage; entry.keys.len()];
            }
        }
        manifest.write(&path).unwrap();
        let p = Project::open(f.project.root()).unwrap();
        assert_eq!(states(&p.status(&ws).unwrap()).len(), 3);
        let report = build(&p, game, &mut ws);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.built.len(), 3);
        for id in &ids {
            for key in &p.entry(id).unwrap().0.keys {
                assert_eq!(ws.change(key).map(|c| c.storage), Some(storage), "{key}");
            }
        }
        assert_eq!(p.status(&ws).unwrap().to_build(), 0);
    }
}

/// W13: a file with new contents, but the size and the time of the old
/// one, was not seen.
#[cfg(unix)]
#[test]
fn a_file_with_its_old_time_is_seen() {
    let f = fixture(Default::default());
    let (p, game) = (&f.project, &f.game);
    let ws = p.workspace(game).unwrap();
    let (id, _) = entry_of(p, "material", "level");
    let path = p.root().join(&id);
    let old = SystemTime::now() - Duration::from_secs(3600);
    let set_time = || {
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(old).unwrap();
    };
    set_time();
    assert!(states(&p.status(&ws).unwrap()).is_empty());
    std::thread::sleep(Duration::from_millis(20));
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    set_time();
    assert_eq!(states(&p.status(&ws).unwrap()), [(id, "modified")]);
}

/// The hashes of a file system without honest times are not trusted when
/// that is asked for.
#[test]
fn a_verified_status_reads_every_file() {
    let f = fixture(Default::default());
    let (p, game) = (&f.project, &f.game);
    let ws = p.workspace(game).unwrap();
    let id = edit_file(p, "Oui");
    p.status(&ws).unwrap();
    // The cache claims the old contents for the file as it is now.
    let mut cache = BuildCache::read(p.root());
    let exported = entry_of(p, "lh2", "text").1.exported.clone();
    let stamp = cache.files.get_mut(&id).unwrap();
    stamp.hashed_ns = u64::MAX;
    stamp.sha256 = "0".repeat(64);
    cache.write(p.root()).unwrap();
    assert_eq!(
        p.unbuilt(&ws).unwrap(),
        [format!("{id}: changed and not built")]
    );
    assert_ne!(BuildCache::read(p.root()).files[&id].sha256, exported);
}

/// A06-05: what a mod of the workspace would lack is told.
#[test]
fn unbuilt_changes_are_told_before_a_release() {
    let f = fixture(Default::default());
    let (p, game) = (&f.project, &f.game);
    let mut ws = p.workspace(game).unwrap();
    assert!(p.unbuilt(&ws).unwrap().is_empty());
    let id = edit_file(p, "Oui");
    assert_eq!(
        p.unbuilt(&ws).unwrap(),
        [format!("{id}: changed and not built")]
    );
    build(p, game, &mut ws);
    assert!(p.unbuilt(&ws).unwrap().is_empty());
    // The mod has an edit of the workspace; it lacks what was undone.
    edit_workspace(game, &mut ws, "Edited");
    assert!(p.unbuilt(&ws).unwrap().is_empty());
    ws.undo().unwrap();
    ws.undo().unwrap();
    assert!(p.unbuilt(&ws).unwrap()[0].contains("undone"));
}

/// A06-10, A06-15: a manifest of somebody else named files outside the
/// project, and a hash that is none stopped the program.
#[test]
fn a_manifest_names_files_of_its_folder_only() {
    let f = fixture(Default::default());
    let root = f.project.root();
    let path = root.join("src/gf2/level.str/stream.toml");
    let good = std::fs::read_to_string(&path).unwrap();
    let (id, _) = entry_of(&f.project, "simgroup", "level");
    let file = id.strip_prefix("src/gf2/level.str/").unwrap();
    let base = entry_of(&f.project, "simgroup", "level")
        .1
        .base
        .clone()
        .unwrap();
    for (from, to) in [
        (file, "../../../evil.json"),
        (file, "/etc/evil.json"),
        (file, "..\\\\..\\\\evil.json"),
        (file, "C:\\\\evil.json"),
        (base.as_str(), "ее"),
        (base.as_str(), "../../x"),
    ] {
        let bad = good.replacen(from, to, 1);
        assert_ne!(bad, good);
        std::fs::write(&path, bad).unwrap();
        let error = Project::open(root).unwrap_err().to_string();
        assert!(error.contains("stream.toml"), "{to}: {error}");
    }
}

/// A06-10: writes followed a link in the project to anywhere.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_project_is_not_written_through() {
    let f = fixture(Default::default());
    let (mut p, game) = (f.project.clone(), &f.game);
    let mut ws = p.workspace(game).unwrap();
    edit_workspace(game, &mut ws, "Edited");
    let (id, _) = entry_of(&p, "lh2", "text");
    let folder = p.root().join(&id).parent().unwrap().to_path_buf();
    let outside = p.root().parent().unwrap().join("outside");
    std::fs::rename(&folder, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &folder).unwrap();
    let name = Path::new(&id).file_name().unwrap();
    let before = std::fs::read(outside.join(name)).unwrap();
    let error = p.pull(game, &ws, &[]).unwrap_err().to_string();
    assert!(error.contains("link out of the project"), "{error}");
    assert_eq!(std::fs::read(outside.join(name)).unwrap(), before);
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
}

/// A06-07: Git with `core.autocrlf` damages the files of a project.
#[test]
fn git_keeps_the_files_byte_for_byte() {
    let f = fixture(Default::default());
    let (p, game) = (&f.project, &f.game);
    let path = p.root().join(".gitattributes");
    let read = || std::fs::read_to_string(&path).unwrap();
    assert!(read().lines().any(|l| l == "* -text"));
    // A project of an older version gets the file with a build, and rules
    // the author wrote stay.
    let mut ws = p.workspace(game).unwrap();
    std::fs::remove_file(&path).unwrap();
    build(p, game, &mut ws);
    assert!(read().contains("* -text"));
    std::fs::write(&path, "*.psd binary").unwrap();
    build(p, game, &mut ws);
    let text = read();
    assert!(text.starts_with("*.psd binary\n") && text.contains("/src/** -text\n"));
    build(p, game, &mut ws);
    assert_eq!(read(), text);
    let document = p.root().parent().unwrap().join("document");
    let new = NewDocument {
        name: "Doc".into(),
        ..Default::default()
    };
    create_document(game, &document, &new).unwrap();
    assert!(document.join(".gitattributes").is_file());
}
