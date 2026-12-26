use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::integrity::{self, Condition, IntegrityOptions};
use super::manager::{Clash, ModApplyOptions, Problem};
use super::package::{ModArchive, write_package};
use super::*;
use crate::workspace::tests::{
    LEVEL, MESH, STRINGS, TEX_DATA, TEXT, edit, fake_game, game_data, key, sample_table, snapshot,
    stream, toc_size,
};
use crate::workspace::{
    AppliedStream, ApplyOptions, FileStamp, NewResourceEdit, PayloadStore, StreamAction,
    StreamState,
};

fn info(id: &str) -> ModInfo {
    ModInfo {
        id: id.to_owned(),
        name: format!("Mod {id}"),
        version: "1.0".to_owned(),
        author: "tester".to_owned(),
        description: "A test mod.\nSecond line.".to_owned(),
        url: Some("https://example.org/mod".to_owned()),
        relations: Default::default(),
        whole_resources: false,
        script_texts: false,
        variants: Vec::new(),
        changes: String::new(),
        saves: String::new(),
    }
}

/// Metadata of a mod without relations, written in format version 1 or 2.
fn old_info(id: &str) -> ModInfo {
    ModInfo {
        relations: Relations::none(),
        ..info(id)
    }
}

/// A workspace in `dir` with the given edits of `gf2/level`.
fn workspace_with(game: &GameInstance, dir: &Path, edits: Vec<(usize, Vec<u8>)>) -> Workspace {
    let mut ws = Workspace::create(dir, game).unwrap();
    let edits: Vec<_> = edits.into_iter().map(|(i, d)| edit(i, d)).collect();
    ws.set_resources(game, "edit", stream(game, LEVEL), &edits)
        .unwrap();
    ws
}

/// Builds a mod package with the given edits of `gf2/level` and returns its path.
fn build_mod(
    game: &GameInstance,
    out_dir: &Path,
    id: &str,
    edits: Vec<(usize, Vec<u8>)>,
) -> PathBuf {
    let ws = workspace_with(game, &out_dir.join(format!("ws-{id}")), edits);
    let out = out_dir.join(format!("{id}.zip"));
    build_from_workspace(&ws, &info(id), None, None, &out).unwrap();
    out
}

fn mesh(byte: u8) -> Vec<u8> {
    vec![byte; 300]
}

fn strings(words: [&str; 2]) -> Vec<u8> {
    sample_table(words).to_bytes().unwrap()
}

// ------------------------------------------------------------------ manifest

/// Part of a workspace takes the sounds of its own operations: an operation
/// of the same name is another one (W18).
#[test]
fn a_part_of_the_workspace_takes_the_sounds_recorded_with_it() {
    let dir = tempfile::tempdir().unwrap();
    crate::testing::write_game(dir.path()).unwrap();
    crate::testing::write_sound(dir.path()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let mut ws = Workspace::create(dir.path().join("ws"), &game).unwrap();
    let text = game.find_stream(crate::testing::TEXT).unwrap();
    let table = crate::testing::sample_table(["Bonjour", "No"]);
    let line = FileKey::archive_entry("audiostreams\\new\\line.exa.snu");
    let theme = FileKey::archive_entry(crate::testing::MUSIC_ENTRY);
    ws.change_resources_and_new_files(
        &game,
        "Edit",
        &[(text, vec![edit(0, table.to_bytes().unwrap())])],
        vec![(line.clone(), b"a new line".to_vec())],
    )
    .unwrap();
    ws.set_file(&game, &theme, b"another theme".to_vec(), "Edit")
        .unwrap();
    let info = ModInfo {
        id: "part".into(),
        name: "Part".into(),
        version: "1.0".into(),
        ..Default::default()
    };
    let files = |keys: Option<&[ResourceKey]>| {
        let built = mod_from_workspace(&ws, &info, keys).unwrap();
        built
            .manifest
            .files
            .iter()
            .map(|f| f.key.clone())
            .collect::<Vec<_>>()
    };
    let keys: Vec<ResourceKey> = ws.changes().map(|c| c.key.clone()).collect();
    assert_eq!(files(Some(&keys)), [line]);
    assert_eq!(files(None).len(), 2);
}

#[test]
fn ids_and_names() {
    for good in ["a", "my-mod_2", "0x"] {
        validate_id(good).unwrap();
    }
    for bad in ["", "-a", "A", "a b", "a/b", "..", "a.b", &"a".repeat(65)] {
        assert!(validate_id(bad).is_err(), "{bad}");
    }
    assert_eq!(
        id_from_name("Restored HQ Billboards"),
        "restored-hq-billboards"
    );
    assert_eq!(id_from_name("  US Font Mod!! "), "us-font-mod");
    assert_eq!(id_from_name("Оружие"), "mod");
}

#[test]
fn manifest_validation_rejects_bad_fields() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let ws = workspace_with(&game, &temp.path().join("ws"), vec![(MESH, mesh(1))]);
    let good = manifest_from_workspace(&ws, &info("good"), None).unwrap();
    good.validate().unwrap();
    assert_eq!(ModManifest::parse(&good.to_json().unwrap()).unwrap(), good);

    let mut cases: Vec<(&str, ModManifest)> = Vec::new();
    let mut m = good.clone();
    m.id = "../evil".into();
    cases.push(("bad mod id", m));
    let mut m = good.clone();
    m.name = " ".into();
    cases.push(("`name` is empty", m));
    let mut m = good.clone();
    m.url = Some("file:///etc/passwd".into());
    cases.push(("http", m));
    let mut m = good.clone();
    m.preview = Some("../preview.png".into());
    cases.push(("preview", m));
    let mut m = good.clone();
    m.resources.push(m.resources[0].clone());
    cases.push(("listed twice", m));
    let mut m = good.clone();
    m.resources[0].payload.sha256 = "zz".into();
    cases.push(("not a SHA-256", m));
    let mut m = good.clone();
    m.resources[0].payload.size = MAX_PAYLOAD_SIZE + 1;
    cases.push(("at most", m));
    let mut m = good.clone();
    m.resources.clear();
    cases.push(("no resources", m));
    let mut m = good.clone();
    m.resources[0].key.stream = "gf2/../x".into();
    cases.push(("bad stream", m));
    let mut m = good.clone();
    m.name = "a\u{7}b".into();
    cases.push(("control", m));
    for (expected, manifest) in cases {
        let error = manifest.validate().unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
    }

    // A newer format gets a clear message, not a complaint about a field.
    let mut json: serde_json::Value = serde_json::from_slice(&good.to_json().unwrap()).unwrap();
    json["format_version"] = 99.into();
    json["resources"] = "something new".into();
    let error = ModManifest::parse(json.to_string().as_bytes()).unwrap_err();
    assert!(
        error.to_string().contains("Update Open Mod Manager"),
        "{error}"
    );
    assert!(ModManifest::parse(b"{\"format\":\"other\"}").is_err());
    assert!(ModManifest::parse(b"not json").is_err());
}

// ------------------------------------------------------------------ packages

#[test]
fn builds_and_reads_a_package_with_a_preview() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let ws = workspace_with(
        &game,
        &temp.path().join("ws"),
        vec![(MESH, mesh(1)), (STRINGS, strings(["Hi", "There"]))],
    );
    let png = crate::resource::pixels::encode_png(1, 1, &[255, 0, 0, 255]).unwrap();
    let preview = Preview::from_image(png.clone()).unwrap();
    assert!(Preview::from_image(b"GIF89a".to_vec()).is_err());
    let out = temp.path().join("out.zip");
    let report = build_from_workspace(&ws, &info("two"), None, Some(&preview), &out).unwrap();
    assert_eq!(report.resources, 2);

    let mut archive = ModArchive::open(&out).unwrap();
    assert!(archive.warnings().is_empty(), "{:?}", archive.warnings());
    let manifest = archive.manifest().clone();
    assert_eq!(manifest.id, "two");
    assert_eq!(manifest.game.profile, game.profile().name);
    assert_eq!(manifest.preview.as_deref(), Some("preview.png"));
    assert_eq!(archive.read_preview().unwrap().unwrap(), png);
    archive.verify().unwrap();
    let mesh_key = key(&game, LEVEL, MESH);
    let resource = manifest
        .resources
        .iter()
        .find(|r| r.key == mesh_key)
        .unwrap();
    assert_eq!(archive.read_payload(&resource.payload).unwrap(), mesh(1));
    assert_eq!(resource.original, Blob::of(&game_data(&game, LEVEL, MESH)));

    // Only selected changes.
    let only = temp.path().join("only.zip");
    build_from_workspace(
        &ws,
        &info("one"),
        Some(std::slice::from_ref(&mesh_key)),
        None,
        &only,
    )
    .unwrap();
    assert_eq!(
        ModArchive::open(&only).unwrap().manifest().resources.len(),
        1
    );
    let other = key(&game, TEXT, 0);
    assert!(build_from_workspace(&ws, &info("x"), Some(&[other]), None, &only).is_err());
}

/// Writes a ZIP with the given entries (name, data, deflated).
fn raw_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

/// Replaces every occurrence of `from` by `to` (same length) in a file.
fn patch_bytes(path: &Path, from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
    let mut data = fs::read(path).unwrap();
    let mut count = 0;
    let mut i = 0;
    while i + from.len() <= data.len() {
        if &data[i..i + from.len()] == from {
            data[i..i + from.len()].copy_from_slice(to);
            count += 1;
            i += from.len();
        } else {
            i += 1;
        }
    }
    assert!(count > 0, "pattern not found");
    fs::write(path, data).unwrap();
}

/// Sets a field of the local and central headers of entry `entry` (by position).
fn patch_headers(
    path: &Path,
    entry: usize,
    local_offset: usize,
    central_offset: usize,
    value: &[u8],
) {
    let mut data = fs::read(path).unwrap();
    let (mut locals, mut centrals) = (0, 0);
    let mut i = 0;
    while i + 4 <= data.len() {
        let field = match &data[i..i + 4] {
            [0x50, 0x4b, 0x03, 0x04] => {
                locals += 1;
                (locals - 1 == entry).then_some(i + local_offset)
            }
            [0x50, 0x4b, 0x01, 0x02] => {
                centrals += 1;
                (centrals - 1 == entry).then_some(i + central_offset)
            }
            _ => None,
        };
        if let Some(at) = field {
            data[at..at + value.len()].copy_from_slice(value);
        }
        i += 1;
    }
    fs::write(path, data).unwrap();
}

/// A valid manifest for one payload of `data`.
fn manifest_for(game: &GameInstance, data: &[u8]) -> ModManifest {
    let mut manifest = ModManifest::new(
        &info("evil"),
        ModGame {
            profile: game.profile().name.to_owned(),
            executable_size: None,
            executable_sha256: None,
            editions: Vec::new(),
        },
    );
    manifest.resources.push(ModResource {
        key: key(game, LEVEL, MESH),
        payload: Blob::of(data),
        original: Blob::of(&game_data(game, LEVEL, MESH)),
        storage: StorageChoice::Keep,
        label: String::new(),
        added: None,
        delta: None,
        removed: false,
    });
    manifest
}

#[test]
fn malicious_packages_are_refused() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("evil.zip");
    let payload = mesh(9);
    let manifest = manifest_for(&game, &payload);
    let json = manifest.to_json().unwrap();
    let payload_name = format!("payloads/{}", Blob::of(&payload).sha256);
    let open_error = |path: &Path| ModArchive::open(path).unwrap_err().to_string();

    // The well-formed package opens.
    raw_zip(&path, &[("mod.json", &json), (&payload_name, &payload)]);
    ModArchive::open(&path).unwrap().verify().unwrap();

    // Unsafe names.
    for name in [
        "../evil",
        "/etc/passwd",
        "a\\b",
        "payloads/../../x",
        "c:/x",
        "./mod.json",
    ] {
        raw_zip(&path, &[("mod.json", &json), (name, b"x")]);
        let error = open_error(&path);
        assert!(error.contains("unsafe name"), "{name}: {error}");
    }
    // A bad payload name.
    raw_zip(&path, &[("mod.json", &json), ("payloads/abc", b"x")]);
    assert!(open_error(&path).contains("not named by a SHA-256"));

    // Two entries with the same name: written as `mod.jsoN`, then renamed.
    raw_zip(
        &path,
        &[
            ("mod.json", &json),
            ("mod.jsoN", b"{}"),
            (&payload_name, &payload),
        ],
    );
    patch_bytes(&path, b"mod.jsoN", b"mod.json");
    let error = open_error(&path);
    assert!(error.contains("same name"), "{error}");

    // A missing payload, and a payload whose contents do not match its name.
    raw_zip(&path, &[("mod.json", &json)]);
    assert!(open_error(&path).contains("missing"));
    let mut wrong = payload.clone();
    wrong[0] ^= 1;
    raw_zip(&path, &[("mod.json", &json), (&payload_name, &wrong)]);
    let mut archive = ModArchive::open(&path).unwrap();
    let error = archive.verify().unwrap_err().to_string();
    assert!(error.contains("damaged"), "{error}");

    // A payload larger than the manifest says.
    raw_zip(
        &path,
        &[("mod.json", &json), (&payload_name, &mesh(9).repeat(2))],
    );
    assert!(open_error(&path).contains("mod.json says"));

    // A ZIP bomb: 64 MiB of zeros declared as 300 bytes in both headers.
    // Reading stops at the declared size instead of inflating everything.
    let bomb = vec![0u8; 64 << 20];
    raw_zip(&path, &[("mod.json", &json), (&payload_name, &bomb)]);
    patch_headers(&path, 1, 22, 24, &300u32.to_le_bytes());
    match ModArchive::open(&path) {
        Ok(mut archive) => {
            let error = archive.verify().unwrap_err().to_string();
            assert!(
                error.contains("declare") || error.contains("damaged"),
                "{error}"
            );
        }
        Err(error) => assert!(error.to_string().contains("ZIP"), "{error}"),
    }

    // A manifest that is not JSON, a missing manifest, an unknown compression method.
    raw_zip(
        &path,
        &[("mod.json", b"\xff\xfe"), (&payload_name, &payload)],
    );
    assert!(open_error(&path).contains("not valid JSON"));
    raw_zip(&path, &[(&payload_name, &payload)]);
    assert!(open_error(&path).contains("no mod.json"));
    raw_zip(&path, &[("mod.json", &json), (&payload_name, &payload)]);
    patch_headers(&path, 1, 8, 10, &12u16.to_le_bytes()); // bzip2
    assert!(open_error(&path).contains("compression"));

    // A symbolic link.
    {
        let file = fs::File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("mod.json", options).unwrap();
        zip.write_all(&json).unwrap();
        zip.add_symlink("link", "/etc/passwd", options).unwrap();
        zip.finish().unwrap();
    }
    assert!(open_error(&path).contains("symbolic link"));

    // Not a ZIP at all.
    fs::write(&path, b"PK\x03\x04 garbage").unwrap();
    assert!(open_error(&path).contains("not a valid ZIP"));

    // Unknown but harmless entries are reported, not extracted.
    raw_zip(
        &path,
        &[
            ("mod.json", &json),
            (&payload_name, &payload),
            ("readme.txt", b"hi"),
        ],
    );
    let archive = ModArchive::open(&path).unwrap();
    assert_eq!(archive.warnings().len(), 1);
}

#[test]
fn writing_refuses_payloads_that_do_not_match() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("out.zip");
    let manifest = manifest_for(&game, &mesh(1));
    let error = write_package(&out, &manifest, None, |_| Ok(mesh(2))).unwrap_err();
    assert!(error.to_string().contains("does not match"), "{error}");
    assert!(!out.exists(), "nothing is left behind");
}

// ------------------------------------------------------------------- manager

#[test]
fn installs_applies_orders_and_uninstalls() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let pristine = snapshot(root);
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(
        &game,
        temp.path(),
        "a",
        vec![(MESH, mesh(1)), (STRINGS, strings(["A", "a"]))],
    );
    let b = build_mod(&game, temp.path(), "b", vec![(MESH, mesh(2))]);

    let mut mods = ModManager::open(&game).unwrap();
    assert!(mods.mods().is_empty());
    let report = mods.install_file(&game, &a, true).unwrap();
    assert_eq!((report.id.as_str(), report.resources), ("a", 2));
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    mods.install_file(&game, &b, true).unwrap();
    assert_eq!(
        snapshot(root),
        pristine,
        "installing does not touch the game"
    );

    // Both change the mesh; b is later and wins.
    let conflicts = mods.conflicts(&game, true).unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].key, key(&game, LEVEL, MESH));
    assert_eq!(conflicts[0].mods, ["a", "b"]);
    assert_eq!(conflicts[0].winner(), "b");
    assert!(!conflicts[0].same_data);

    let report = mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(
        report.streams,
        [(LEVEL.to_owned(), StreamAction::Rebuilt(2))]
    );
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(2));
    assert_eq!(game_data(&game, LEVEL, STRINGS), strings(["A", "a"]));
    let level = fs::read(root.join("gf2/level.str")).unwrap();
    assert_eq!(
        toc_size(root, LEVEL) as u64,
        crate::container::ustream::StreamLayout::parse(&level)
            .unwrap()
            .total_data_size()
    );
    let status = mods.status(&game).unwrap();
    assert!(status.streams.iter().all(|s| s.up_to_date));
    assert_eq!(mods.held_streams(&game).unwrap(), [LEVEL]);

    // Reorder: a wins.
    mods.move_mod("a", 1).unwrap();
    assert_eq!(mods.mods()[1].id, "a");
    assert!(!mods.status(&game).unwrap().streams[0].up_to_date);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(1));

    // The order and enabled state survive reopening.
    mods.set_enabled("a", false).unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    assert_eq!(
        mods.mods()
            .iter()
            .map(|m| (m.id.as_str(), m.enabled))
            .collect::<Vec<_>>(),
        [("b", true), ("a", false)]
    );
    assert!(mods.conflicts(&game, true).unwrap().is_empty());
    assert_eq!(mods.conflicts(&game, false).unwrap().len(), 1);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(2));
    assert_eq!(
        game_data(&game, LEVEL, STRINGS),
        sample_table(["Hello", "World"]).to_bytes().unwrap()
    );

    // An update keeps the place and the state.
    let b2 = build_mod(&game, &temp.path().join("v2"), "b", vec![(MESH, mesh(3))]);
    let report = mods.install_file(&game, &b2, false).unwrap();
    assert_eq!(report.replaced_version.as_deref(), Some("1.0"));
    assert_eq!(mods.mods()[0].id, "b");
    assert!(mods.mods()[0].enabled);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(3));

    // Uninstalling everything and applying restores the game byte for byte.
    mods.uninstall("a").unwrap();
    mods.uninstall("b").unwrap();
    assert!(mods.uninstall("b").is_err());
    let report = mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(report.streams, [(LEVEL.to_owned(), StreamAction::Restored)]);
    assert_eq!(snapshot(root), pristine);
    assert!(!mods.has_written());
    let leftovers: Vec<_> = fs::read_dir(mods.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        leftovers
            .iter()
            .all(|n| n.ends_with(".json") || n == "lock"),
        "{leftovers:?}"
    );
}

#[test]
fn unapply_restores_originals_and_keeps_the_mods() {
    let (dir, game) = fake_game();
    let pristine = snapshot(dir.path());
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_ne!(snapshot(dir.path()), pristine);
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);
    assert_eq!(mods.mods().len(), 1);
    assert!(!mods.status(&game).unwrap().streams[0].up_to_date);
}

#[test]
fn applying_tells_its_progress() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    let mut seen = Vec::new();
    mods.apply_with_progress(&game, ModApplyOptions::default(), &mut |p| {
        seen.push((p.done, p.total, p.stream.to_owned()));
    })
    .unwrap();
    assert_eq!(seen, [(0, 1, LEVEL.to_owned()), (1, 1, String::new())]);
    seen.clear();
    mods.unapply_with_progress(&game, false, &mut |p| {
        seen.push((p.done, p.total, p.stream.to_owned()));
    })
    .unwrap();
    assert_eq!(seen, [(0, 1, LEVEL.to_owned()), (1, 1, String::new())]);
}

/// `(id, enabled)` of the installed mods in load order.
fn order(mods: &ModManager) -> Vec<(String, bool)> {
    mods.mods()
        .iter()
        .map(|m| (m.id.clone(), m.enabled))
        .collect()
}

fn pairs(list: &[(&str, bool)]) -> Vec<(String, bool)> {
    list.iter()
        .map(|(id, on)| ((*id).to_owned(), *on))
        .collect()
}

#[test]
fn sets_of_mods_are_saved_and_switched() {
    use super::manager::SetEntry;
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    for (id, byte) in [("a", 1), ("b", 2), ("c", 3)] {
        let path = build_mod(&game, temp.path(), id, vec![(MESH, mesh(byte))]);
        mods.install_file(&game, &path, true).unwrap();
    }
    assert!(mods.sets().unwrap().is_empty());
    assert_eq!(mods.current_set(), None);
    mods.save_set(" All ").unwrap();
    assert_eq!(mods.current_set().as_deref(), Some("All"));

    mods.set_enabled("b", false).unwrap();
    mods.move_mod("c", 0).unwrap();
    assert_eq!(mods.current_set(), None);
    mods.save_set("Light").unwrap();
    assert_eq!(
        mods.sets()
            .unwrap()
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["All", "Light"]
    );

    // Switching sets restores order and enabled mods, and survives reopening.
    assert!(mods.use_set("All").unwrap().is_empty());
    assert_eq!(
        order(&mods),
        pairs(&[("a", true), ("b", true), ("c", true)])
    );
    let mut mods = ModManager::open(&game).unwrap();
    assert_eq!(mods.current_set().as_deref(), Some("All"));
    mods.use_set("Light").unwrap();
    assert_eq!(
        order(&mods),
        pairs(&[("c", true), ("a", true), ("b", false)])
    );

    // A set's mod that is gone is reported; a mod the set does not know is
    // disabled after its mods.
    mods.uninstall("a").unwrap();
    let d = build_mod(&game, temp.path(), "d", vec![(MESH, mesh(4))]);
    mods.install_file(&game, &d, true).unwrap();
    assert_eq!(mods.use_set("All").unwrap(), ["a"]);
    assert_eq!(
        order(&mods),
        pairs(&[("b", true), ("c", true), ("d", false)])
    );
    assert_eq!(
        mods.arrange(&[SetEntry {
            choice: None,
            id: "d".into(),
            enabled: true
        }])
        .unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        order(&mods),
        pairs(&[("d", true), ("b", false), ("c", false)])
    );

    // Replacing and deleting.
    mods.save_set("Light").unwrap();
    assert_eq!(mods.sets().unwrap()[1].mods.len(), 3);
    assert!(mods.delete_set("All").unwrap());
    assert!(!mods.delete_set("All").unwrap());
    assert!(mods.use_set("All").is_err());
    for bad in ["", "   ", "a\nb", &"x".repeat(65)] {
        assert!(mods.save_set(bad).is_err(), "{bad:?}");
    }

    // A name for a new set that no set has, within the limit of a name.
    assert_eq!(mods.free_set_name("Before").unwrap(), "Before");
    assert_eq!(mods.free_set_name(" Light\n").unwrap(), "Light (2)");
    mods.save_set("Light (2)").unwrap();
    assert_eq!(mods.free_set_name("Light").unwrap(), "Light (3)");
    let long = "x".repeat(80);
    assert_eq!(mods.free_set_name(&long).unwrap(), "x".repeat(64));
    mods.save_set(&"x".repeat(64)).unwrap();
    assert_eq!(
        mods.free_set_name(&long).unwrap(),
        format!("{} (2)", "x".repeat(60))
    );
    assert!(mods.free_set_name(" \n").is_err());
}

/// Stage 108: which mods the files of the game hold — not the same as which
/// are enabled — and an arrangement that is written at once or not made.
#[test]
fn the_game_tells_which_mods_it_holds() {
    use super::manager::SetEntry;
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    for (id, index, byte) in [("a", MESH, 1), ("b", TEX_DATA, 2), ("c", MESH, 3)] {
        let path = build_mod(&game, temp.path(), id, vec![(index, vec![byte; 300])]);
        mods.install_file(&game, &path, id != "c").unwrap();
    }
    let held = |mods: &ModManager| -> Vec<(String, bool)> {
        let in_game = mods.in_game(&game).unwrap();
        in_game
            .mods
            .iter()
            .map(|m| (m.id.clone(), m.written))
            .collect()
    };
    assert_eq!(
        held(&mods),
        pairs(&[("a", false), ("b", false), ("c", false)])
    );
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(
        held(&mods),
        pairs(&[("a", true), ("b", true), ("c", false)])
    );
    let in_game = mods.in_game(&game).unwrap();
    assert_eq!(in_game.leftover, 0);
    assert_eq!(in_game.get("a").unwrap().version, "1.0");
    assert_eq!(
        in_game.get("a").unwrap().sha256,
        mods.get("a").unwrap().manifest.sha256()
    );
    assert_ne!(
        in_game.get("a").unwrap().sha256,
        in_game.get("b").unwrap().sha256
    );
    // A mod enabled since waits for a write; the mod whose resource it will
    // win is in the game until then.
    mods.set_enabled("c", true).unwrap();
    assert_eq!(
        held(&mods),
        pairs(&[("a", true), ("b", true), ("c", false)])
    );
    // Written, the winner is in the game and the mod under it is as
    // written as it can be.
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(held(&mods), pairs(&[("a", true), ("b", true), ("c", true)]));
    // The winner switched off: the game holds its data, not the other's.
    mods.set_enabled("c", false).unwrap();
    assert_eq!(
        held(&mods),
        pairs(&[("a", false), ("b", true), ("c", false)])
    );
    assert_eq!(mods.in_game(&game).unwrap().leftover, 0);
    mods.set_enabled("a", false).unwrap();
    assert_eq!(mods.in_game(&game).unwrap().leftover, 1);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(mods.in_game(&game).unwrap().leftover, 0);

    // An arrangement and its write are one change.
    let entry = |id: &str, enabled| SetEntry {
        id: id.to_owned(),
        enabled,
        choice: None,
    };
    let wanted = [entry("c", true), entry("b", true), entry("gone", true)];
    let (missing, report) = mods
        .arrange_and_apply(&game, &wanted, ModApplyOptions::default(), &mut |_| {})
        .unwrap();
    assert_eq!(missing, ["gone"]);
    assert!(!report.written.is_empty());
    assert_eq!(
        order(&mods),
        pairs(&[("c", true), ("b", true), ("a", false)])
    );
    assert_eq!(
        held(&mods),
        pairs(&[("c", true), ("b", true), ("a", false)])
    );
    // A write that is refused (another program changed a stream) leaves the
    // arrangement as it was.
    let path = &stream(&game, LEVEL);
    let path = &game.streams()[*path].path;
    let mut data = fs::read(path).unwrap();
    data.extend_from_slice(b"changed by another program");
    fs::write(path, &data).unwrap();
    let before = order(&mods);
    let error = mods
        .arrange_and_apply(
            &game,
            &[entry("a", true), entry("b", true)],
            ModApplyOptions::default(),
            &mut |_| {},
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("changed"), "{error}");
    assert_eq!(order(&mods), before);
    assert_eq!(order(&ModManager::open(&game).unwrap()), before);
}

#[test]
fn a_removed_mod_comes_back_in_its_place() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    for (id, byte) in [("a", 1), ("b", 2), ("c", 3)] {
        let path = build_mod(&game, temp.path(), id, vec![(MESH, mesh(byte))]);
        mods.install_file(&game, &path, true).unwrap();
    }
    mods.set_enabled("b", false).unwrap();
    let removed = mods.remove_undoable("b").unwrap();
    assert_eq!(removed.name, "Mod b");
    assert_eq!(order(&mods), pairs(&[("a", true), ("c", true)]));
    assert!(!mods.dir().join("b").exists());
    // Gone after reopening too, until restored.
    let mut mods = ModManager::open(&game).unwrap();
    assert!(mods.get("b").is_none());
    mods.restore_removed(&removed).unwrap();
    assert_eq!(
        order(&mods),
        pairs(&[("a", true), ("b", false), ("c", true)])
    );
    let b = mods.get("b").unwrap();
    assert!(b.problem.is_none());
    assert_eq!(b.source, "b.zip");
    assert!(mods.restore_removed(&removed).is_err(), "installed again");

    // Discarded files are deleted; leftovers of a stopped program too.
    let removed = mods.remove_undoable("a").unwrap();
    mods.discard_removed(&removed).unwrap();
    assert!(mods.restore_removed(&removed).is_err());
    mods.remove_undoable("c").unwrap();
    assert_eq!(mods.purge_removed().unwrap(), 1);
    let leftovers: Vec<_> = fs::read_dir(mods.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn mods_that_do_not_fit_are_refused() {
    let (dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();

    // Another tool changes the mesh in the game (no backups): the original
    // the mod expects is no longer there.
    let other = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(other.path(), &game).unwrap();
    ws.set_resources(&game, "other", stream(&game, LEVEL), &[edit(MESH, mesh(8))])
        .unwrap();
    ws.apply(&game, ApplyOptions::default()).unwrap();
    // Forget the backup and who wrote, as a tool without them would leave
    // the game.
    fs::remove_dir_all(dir.path().join("_doctor_toolkit/backups")).unwrap();
    fs::remove_file(dir.path().join(crate::workspace::ledger::LEDGER_FILE)).unwrap();

    let issues = mods.check(&game).unwrap();
    assert_eq!(issues.len(), 1);
    assert!(matches!(issues[0].problem, Problem::OriginalDiffers { .. }));
    assert!(!issues[0].is_fatal());
    let error = mods.apply(&game, ModApplyOptions::default()).unwrap_err();
    assert!(error.to_string().contains("not the originals"), "{error}");
    let report = mods
        .apply(
            &game,
            ModApplyOptions {
                ignore_compatibility: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!report.warnings.is_empty());
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(1));

    // A mod for a resource the game does not have cannot be applied at all.
    let mut manifest = manifest_for(&game, &mesh(5));
    manifest.id = "ghost".into();
    manifest.resources[0].key.ids = [0xdead; 4];
    let ghost = temp.path().join("ghost.zip");
    write_package(&ghost, &manifest, None, |_| Ok(mesh(5))).unwrap();
    let report = mods.install_file(&game, &ghost, true).unwrap();
    assert!(
        report
            .issues
            .iter()
            .all(|i| i.problem == Problem::ResourceMissing)
    );
    let error = mods
        .apply(
            &game,
            ModApplyOptions {
                ignore_compatibility: true,
                force: true,
            },
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("do not fit this game"),
        "{error}"
    );

    // A mod for another game is not installed.
    let mut manifest = manifest_for(&game, &mesh(5));
    manifest.game.profile = "Dead Space (PC)".into();
    let foreign = temp.path().join("foreign.zip");
    write_package(&foreign, &manifest, None, |_| Ok(mesh(5))).unwrap();
    let error = mods.install_file(&game, &foreign, true).unwrap_err();
    assert!(error.to_string().contains("made for Dead Space"), "{error}");

    // Neither is a file that is not a mod.
    let junk = temp.path().join("junk.bin");
    fs::write(&junk, b"hello world").unwrap();
    assert!(mods.install_file(&game, &junk, true).is_err());
    assert_eq!(mods.mods().len(), 2);
}

#[test]
fn a_damaged_installed_mod_is_kept_but_cannot_be_applied() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    fs::write(mods.mods()[0].dir().join(MANIFEST_NAME), b"{").unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    assert!(mods.mods()[0].problem.is_some());
    assert!(!mods.mods()[0].enabled);
    assert!(mods.set_enabled("a", true).is_err());
    mods.uninstall("a").unwrap();
    assert!(mods.mods().is_empty());
}

#[test]
fn the_workspace_and_the_mods_do_not_write_at_the_same_time() {
    let (dir, game) = fake_game();
    let pristine = snapshot(dir.path());
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();

    // The editor's workspace has its change in the game: the mods wait.
    let mut ws = Workspace::for_game(&game, None).unwrap();
    ws.set_resources(
        &game,
        "edit",
        stream(&game, LEVEL),
        &[edit(STRINGS, strings(["W", "w"]))],
    )
    .unwrap();
    ws.apply(&game, ApplyOptions::default()).unwrap();
    let error = mods.apply(&game, ModApplyOptions::default()).unwrap_err();
    assert!(
        error.to_string().contains("workspace has its changes"),
        "{error}"
    );
    let error = mods
        .apply(
            &game,
            ModApplyOptions {
                force: true,
                ignore_compatibility: true,
            },
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("workspace"),
        "force does not override"
    );

    // The workspace goes out, the mods come in; now the workspace waits.
    ws.unapply(&game, false).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    let error = ws.apply(&game, ApplyOptions::default()).unwrap_err();
    assert!(
        error.to_string().contains("mod manager has mods"),
        "{error}"
    );
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(1));

    // The author installs the workspace as a mod instead: it goes last and wins.
    let report = mods
        .install_workspace(&game, &ws, &info("my-work"), None)
        .unwrap();
    assert_eq!(report.resources, 1);
    assert_eq!(mods.mods().last().unwrap().id, "my-work");
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, STRINGS), strings(["W", "w"]));
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(1));

    // Restoring the originals lets the workspace write again.
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);
    ws.apply(&game, ApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, STRINGS), strings(["W", "w"]));
}

// ---------------------------------------------------------------------- vpat

/// One resource of a test patch: type id, ids (`None`: addressed by type),
/// operation, data.
type VpatEntry = (u32, Option<[u32; 4]>, u32, Vec<u8>);

/// Writes a `.vpat` file: (path in the patch, file flags, resources). A file
/// with resources addressed by type gets flag 2 whatever `flags` says.
fn write_vpat_full(
    path: &Path,
    name: &str,
    patch_flags: u32,
    files: &[(&str, u32, Vec<VpatEntry>)],
) {
    let put = |out: &mut Vec<u8>, value: u32| out.extend_from_slice(&value.to_le_bytes());
    let mut out = Vec::new();
    out.extend_from_slice(b"VPAT");
    put(&mut out, 1);
    for text in [name, "someone"] {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    for value in [3u32, 2, 0x1234_5678, patch_flags, files.len() as u32] {
        put(&mut out, value);
    }
    for (file, flags, resources) in files {
        out.extend_from_slice(file.as_bytes());
        out.push(0);
        let (by_ids, by_type): (Vec<_>, Vec<_>) = resources.iter().partition(|r| r.1.is_some());
        let flags = if by_type.is_empty() {
            *flags
        } else {
            flags | vpat::FILE_FLAG_BY_TYPE
        };
        for value in [0u32, flags, by_ids.len() as u32] {
            put(&mut out, value);
        }
        for (type_id, ids, operation, data) in by_ids {
            for value in ids.unwrap() {
                put(&mut out, value);
            }
            for value in [*type_id, *operation, data.len() as u32] {
                put(&mut out, value);
            }
            out.extend_from_slice(data);
        }
        if !by_type.is_empty() {
            out.push(by_type.len() as u8);
            for (type_id, _, operation, data) in by_type {
                for value in [*type_id, *operation, data.len() as u32] {
                    put(&mut out, value);
                }
                out.extend_from_slice(data);
            }
        }
    }
    fs::write(path, out).unwrap();
}

/// Writes a `.vpat` file as the old toolkit did: every resource replaced by ids.
/// A resource replaced by ids in an old-style patch: ids, type id, data.
type OldVpatEntry = ([u32; 4], u32, Vec<u8>);

fn write_vpat(path: &Path, name: &str, files: &[(&str, Vec<OldVpatEntry>)]) {
    let files: Vec<_> = files
        .iter()
        .map(|(file, resources)| {
            let resources = resources
                .iter()
                .map(|(ids, type_id, data)| (*type_id, Some(*ids), 1, data.clone()))
                .collect();
            (*file, 1, resources)
        })
        .collect();
    write_vpat_full(path, name, 0, &files);
}

fn vpat_resource(game: &GameInstance, index: usize, data: Vec<u8>) -> OldVpatEntry {
    let key = key(game, LEVEL, index);
    (key.ids, key.type_id, data)
}

/// The fake game with more resources at the end of `gf2/level`: (type tag, ids, data).
fn fake_game_with(extra: &[(&[u8], [u32; 4], Vec<u8>)]) -> (tempfile::TempDir, GameInstance) {
    use crate::container::ustream::{FileHeader, Storage, StreamLayout, StreamWriter};
    let (dir, game) = fake_game();
    let root = dir.path();
    let file = game.open_stream(stream(&game, LEVEL)).unwrap();
    let mut writer = StreamWriter::new(&FileHeader::GF2_PC, crate::io::Endian::Little);
    for (i, resource) in file.layout().resources.iter().enumerate() {
        writer
            .push_resource(
                &resource.header,
                &file.resource_data(i).unwrap(),
                Storage::Raw,
            )
            .unwrap();
    }
    for (tag, ids, data) in extra {
        let header = crate::workspace::tests::header(tag, *ids);
        writer.push_resource(&header, data, Storage::Raw).unwrap();
    }
    let level = writer.finish();
    drop(file);
    fs::write(root.join("gf2/level.str"), &level).unwrap();
    let size = |data: &[u8]| StreamLayout::parse(data).unwrap().total_data_size();
    let text = fs::read(root.join("gf2/text/abcd.str")).unwrap();
    let toc = crate::workspace::tests::toc_bytes(&[(LEVEL, size(&level)), (TEXT, size(&text))]);
    let toc = crate::toc::Toc::parse(&toc).unwrap();
    fs::write(root.join("gf2/level.toc"), toc.to_bytes().unwrap()).unwrap();
    let game = GameInstance::open(root).unwrap();
    (dir, game)
}

/// The fake game with a `lighttoc` with zero ids, addressed by type in patches.
fn fake_game_with_zero_ids() -> (tempfile::TempDir, GameInstance) {
    fake_game_with(&[(b"lighttoc", vpat::BY_TYPE_IDS, vec![5; 16])])
}

#[test]
fn vpat_patches_are_read_and_installed() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("My Patch.vpat");
    write_vpat(
        &path,
        "My Patch",
        &[
            (
                "gf2\\level.str",
                vec![
                    vpat_resource(&game, MESH, mesh(4)),
                    vpat_resource(&game, TEX_DATA, vec![1; 8]),
                    ([2; 4], 1, vec![0; 4]),
                ],
            ),
            ("gf2\\missing.str", vec![([2; 4], 1, vec![0; 4])]),
        ],
    );
    let patch = vpat::VpatPatch::open(&path).unwrap();
    assert_eq!(patch.name, "My Patch");
    assert_eq!(patch.author, "someone");
    assert_eq!((patch.version, patch.game, patch.flags), (3, 2, 0));
    assert_eq!(patch.files[0].stream, LEVEL);
    assert_eq!(
        (patch.files[0].stream_version, patch.files[0].flags),
        (0, 1)
    );
    assert_eq!(
        patch.files[0].resources[0].operation,
        vpat::VpatOperation::Modify
    );
    assert!(!patch.files[0].resources[0].by_type);
    assert_eq!(patch.resource_count(), 4);
    assert_eq!(
        patch.read_data(&patch.files[0].resources[0]).unwrap(),
        mesh(4)
    );

    let mut mods = ModManager::open(&game).unwrap();
    let report = mods.install_file(&game, &path, true).unwrap();
    assert_eq!(report.id, "my-patch");
    assert_eq!(report.resources, 2);
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    let installed = &mods.mods()[0];
    assert_eq!(installed.manifest.converted_from.as_deref(), Some("vpat"));
    assert_eq!(installed.manifest.version, "3");
    assert_eq!(installed.manifest.format_version, 1, "replacements only");
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(4));
    assert_eq!(game_data(&game, LEVEL, TEX_DATA), vec![1; 8]);
}

/// Resources addressed by type, added resources and operations other than
/// modify, as another EARS editor writes them.
#[test]
fn vpat_resources_by_type_and_added_resources_install() {
    let (_dir, game) = fake_game_with_zero_ids();
    let lighttoc = crate::hash::sdbm(b"lighttoc");
    let variabledictionary = crate::hash::sdbm(b"variabledictionary");
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("by-type.vpat");
    let mesh_key = key(&game, LEVEL, MESH);
    write_vpat_full(
        &path,
        "By type",
        vpat::PATCH_FLAG_INCREMENT_VERSION,
        &[(
            "gf2\\level.str",
            1,
            vec![
                // Replaced by ids, added by ids, skipped (operation 0).
                (mesh_key.type_id, Some(mesh_key.ids), 1, mesh(9)),
                (mesh_key.type_id, Some([0x77; 4]), 3, mesh(8)),
                (mesh_key.type_id, Some([0x78; 4]), 0, mesh(7)),
                // Replaced by type, added by type, by type but not in the stream.
                (lighttoc, None, 1, vec![6; 16]),
                (variabledictionary, None, 3, vec![1, 2, 3]),
                (crate::hash::sdbm(b"bricknmortarres"), None, 1, vec![1]),
            ],
        )],
    );
    let patch = vpat::VpatPatch::open(&path).unwrap();
    assert_eq!(patch.flags, vpat::PATCH_FLAG_INCREMENT_VERSION);
    let file = &patch.files[0];
    assert_eq!(file.flags, vpat::FILE_FLAG_NONE | vpat::FILE_FLAG_BY_TYPE);
    let ops: Vec<_> = file
        .resources
        .iter()
        .map(|r| (r.operation, r.by_type, r.ids))
        .collect();
    use vpat::VpatOperation as Op;
    assert_eq!(
        ops,
        [
            (Op::Modify, false, mesh_key.ids),
            (Op::Add, false, [0x77; 4]),
            (Op::None, false, [0x78; 4]),
            (Op::Modify, true, [0; 4]),
            (Op::Add, true, [0; 4]),
            (Op::Modify, true, [0; 4]),
        ]
    );

    let mut mods = ModManager::open(&game).unwrap();
    let report = mods.install_file(&game, &path, true).unwrap();
    assert_eq!((report.resources, report.added), (4, 2), "{report:?}");
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    let manifest = &mods.mods()[0].manifest;
    assert_eq!(manifest.format_version, ADDING_VERSION);
    let added = manifest
        .resources
        .iter()
        .find(|r| r.key.ids == [0x77; 4])
        .unwrap();
    let added_info = added.added.as_ref().unwrap();
    // The policy and alignment of the mesh already in the stream.
    assert_eq!(added_info.mem_policy, crate::hash::sdbm(b"default"));
    assert_eq!(added_info.before, None);
    mods.apply(&game, ModApplyOptions::default()).unwrap();

    let file = game.open_stream(stream(&game, LEVEL)).unwrap();
    let data_of = |type_id: u32, ids: [u32; 4]| {
        let i = file
            .layout()
            .resources
            .iter()
            .position(|r| r.header.type_id == type_id && r.header.ids == ids)
            .unwrap();
        file.resource_data(i).unwrap()
    };
    assert_eq!(data_of(mesh_key.type_id, mesh_key.ids), mesh(9));
    assert_eq!(data_of(mesh_key.type_id, [0x77; 4]), mesh(8));
    assert_eq!(data_of(lighttoc, [0; 4]), vec![6; 16]);
    assert_eq!(data_of(variabledictionary, [0; 4]), vec![1, 2, 3]);
    assert!(
        !file
            .layout()
            .resources
            .iter()
            .any(|r| r.header.ids == [0x78; 4])
    );
}

#[test]
fn vpat_removals_and_ambiguous_types_are_refused() {
    let (_dir, game) = fake_game_with_zero_ids();
    let temp = tempfile::tempdir().unwrap();
    let store = PayloadStore::new(temp.path().join("store"));
    let path = temp.path().join("remove.vpat");
    let mesh_key = key(&game, LEVEL, MESH);
    write_vpat_full(
        &path,
        "Remove",
        0,
        &[(
            "gf2\\level.str",
            1,
            vec![
                (mesh_key.type_id, Some(mesh_key.ids), 1, mesh(9)),
                (mesh_key.type_id, Some(mesh_key.ids), 2, Vec::new()),
            ],
        )],
    );
    let patch = vpat::VpatPatch::open(&path).unwrap();
    assert_eq!(
        patch.files[0].resources[1].operation,
        vpat::VpatOperation::Remove
    );
    let error = patch.to_mod(&game, &store).unwrap_err().to_string();
    assert!(error.contains("removes 1 resource"), "{error}");
    assert!(error.contains(&mesh_key.to_string()), "{error}");

    // Two resources of the type with zero ids: addressing by type is ambiguous.
    let (_dir2, game2) = fake_game_with(&[
        (b"lighttoc", vpat::BY_TYPE_IDS, vec![5; 16]),
        (b"lighttoc", vpat::BY_TYPE_IDS, vec![1; 4]),
    ]);
    write_vpat_full(
        &path,
        "Ambiguous",
        0,
        &[(
            "gf2\\level.str",
            1,
            vec![(crate::hash::sdbm(b"lighttoc"), None, 1, vec![3; 4])],
        )],
    );
    let patch = vpat::VpatPatch::open(&path).unwrap();
    let error = patch.to_mod(&game2, &store).unwrap_err().to_string();
    assert!(error.contains("2 resources of type lighttoc"), "{error}");
}

#[test]
fn malformed_vpat_patches_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("p.vpat");
    write_vpat(
        &path,
        "P",
        &[("gf2\\level.str", vec![([2; 4], 1, vec![7; 100])])],
    );
    let good = fs::read(&path).unwrap();
    vpat::VpatPatch::open(&path).unwrap();
    for cut in [3, 10, 30, good.len() - 1] {
        fs::write(&path, &good[..cut]).unwrap();
        assert!(vpat::VpatPatch::open(&path).is_err(), "cut at {cut}");
    }
    let mut extra = good.clone();
    extra.push(0);
    fs::write(&path, &extra).unwrap();
    assert!(vpat::VpatPatch::open(&path).is_err(), "trailing data");
    // A size far beyond the file.
    let mut huge = good.clone();
    let at = good.len() - 100 - 4;
    huge[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    fs::write(&path, &huge).unwrap();
    assert!(vpat::VpatPatch::open(&path).is_err());
    // An unknown operation.
    let mut bad_op = good.clone();
    let at = good.len() - 100 - 8;
    bad_op[at..at + 4].copy_from_slice(&4u32.to_le_bytes());
    fs::write(&path, &bad_op).unwrap();
    let error = vpat::VpatPatch::open(&path).unwrap_err().to_string();
    assert!(error.contains("unknown operation 4"), "{error}");
    // Unknown flags of a file.
    let file_flags = 4 + 4 + 2 + 8 + 20 + "gf2\\level.str".len() + 1 + 4;
    let mut bad_flags = good.clone();
    bad_flags[file_flags..file_flags + 4].copy_from_slice(&8u32.to_le_bytes());
    fs::write(&path, &bad_flags).unwrap();
    assert!(vpat::VpatPatch::open(&path).is_err());
    // Flag 2 promises a block of resources addressed by type that is missing.
    let mut no_block = good.clone();
    no_block[file_flags..file_flags + 4].copy_from_slice(&3u32.to_le_bytes());
    fs::write(&path, &no_block).unwrap();
    assert!(vpat::VpatPatch::open(&path).is_err());
    // … and with the block it reads.
    no_block.push(0);
    fs::write(&path, &no_block).unwrap();
    assert_eq!(vpat::VpatPatch::open(&path).unwrap().files[0].flags, 3);
    // Another game.
    let mut other = good;
    let at = 4 + 4 + 2 + 8 + 4;
    other[at..at + 4].copy_from_slice(&7u32.to_le_bytes());
    fs::write(&path, &other).unwrap();
    let patch = vpat::VpatPatch::open(&path).unwrap();
    assert_eq!(patch.game, 7);
    let (_dir, game) = fake_game();
    let store = PayloadStore::new(temp.path().join("store"));
    assert!(patch.to_mod(&game, &store).is_err());
}

// ----------------------------------------------------------------- integrity

#[test]
fn integrity_names_who_changed_what() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let none = |_: usize, _: usize| {};
    let report = integrity::check(&game, IntegrityOptions::default(), none).unwrap();
    assert_eq!(report.files.len(), 3);
    assert_eq!(report.count(Condition::Unverified), 3);
    assert!(report.old_toolkit.is_none());

    // A reference list made now makes every file verifiable.
    assert_eq!(integrity::save_reference(&game, none).unwrap(), 3);
    let full = IntegrityOptions { full: true };
    let report = integrity::check(&game, full, none).unwrap();
    assert_eq!(report.count(Condition::Original), 3);

    // Mods written by the manager.
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, vec![1; 400])]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    let report = integrity::check(&game, full, none).unwrap();
    let conditions: Vec<_> = report
        .files
        .iter()
        .map(|f| (f.rel_path.as_str(), f.condition))
        .collect();
    assert_eq!(
        conditions,
        [
            ("gf2/level.str", Condition::Mods),
            ("gf2/level.toc", Condition::Mods),
            ("gf2/text/abcd.str", Condition::Original),
        ]
    );

    // Another program rewrites a file the toolkit has never touched.
    let text = root.join("gf2/text/abcd.str");
    let mut data = fs::read(&text).unwrap();
    let last = data.len() - 1;
    data[last] ^= 0xff;
    fs::write(&text, &data).unwrap();
    let report = integrity::check(&game, full, none).unwrap();
    assert_eq!(report.files[2].condition, Condition::DiffersFromReference);
    let quick = integrity::check(&game, IntegrityOptions::default(), none).unwrap();
    assert_eq!(
        quick.files[2].condition,
        Condition::Unverified,
        "same size, not hashed"
    );

    // ... and one the mod manager wrote.
    let level = root.join("gf2/level.str");
    let mut data = fs::read(&level).unwrap();
    let last = data.len() - 1;
    data[last] ^= 0xff;
    fs::write(&level, &data).unwrap();
    let report = integrity::check(&game, full, none).unwrap();
    assert_eq!(report.files[0].condition, Condition::OtherProgram);
    assert!(report.temp_files.is_empty());
}

/// A game patched by the old toolkit: its backup holds the original, the
/// game file the patched version, and the patch is listed as installed.
#[test]
fn a_game_patched_by_the_old_toolkit_is_taken_over() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let pristine = snapshot(root);
    let old = root.join("_toolkit");
    fs::create_dir_all(old.join("backups/gf2")).unwrap();
    fs::create_dir_all(old.join("installed_patches")).unwrap();
    fs::copy(
        root.join("gf2/level.str"),
        old.join("backups/gf2/level.str"),
    )
    .unwrap();
    write_vpat(
        &old.join("installed_patches/Old Mesh.vpat"),
        "Old Mesh",
        &[("gf2\\level.str", vec![vpat_resource(&game, MESH, mesh(6))])],
    );
    fs::write(
        old.join("game_instance.xml"),
        "<instance><installed_patches><patch>Old Mesh.vpat</patch></installed_patches></instance>",
    )
    .unwrap();
    // The old toolkit's result: the mesh replaced, the table of contents untouched.
    let other = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(other.path(), &game).unwrap();
    ws.set_resources(&game, "old", stream(&game, LEVEL), &[edit(MESH, mesh(6))])
        .unwrap();
    ws.apply(&game, ApplyOptions::default()).unwrap();
    fs::remove_dir_all(root.join("_doctor_toolkit")).unwrap();
    fs::write(root.join("gf2/level.toc"), &pristine["gf2/level.toc"]).unwrap();
    let game = GameInstance::open(root).unwrap();

    let none = |_: usize, _: usize| {};
    let report = integrity::check(&game, IntegrityOptions::default(), none).unwrap();
    assert_eq!(report.files[0].condition, Condition::OldToolkit);
    let old_toolkit = report.old_toolkit.unwrap();
    assert_eq!(old_toolkit.installed_patches, ["Old Mesh.vpat"]);
    assert_eq!(old_toolkit.backups, ["gf2/level.str"]);

    // A converted patch takes its originals from the old backup.
    let mut mods = ModManager::open(&game).unwrap();
    let import = mods.import_old_toolkit(&game).unwrap();
    assert_eq!(import.adopted, ["gf2/level.str"]);
    let (name, result) = &import.installed[0];
    assert_eq!(name, "Old Mesh.vpat");
    let installed = result.as_ref().unwrap();
    assert!(installed.issues.is_empty(), "{:?}", installed.issues);
    let resource = &mods.mods()[0].manifest.resources[0];
    assert_eq!(resource.original, Blob::of(&mesh(7)));

    // The patched file now differs from the adopted original: applying
    // needs force and leaves the game in the same state, with a correct TOC.
    let error = mods.apply(&game, ModApplyOptions::default()).unwrap_err();
    assert!(error.to_string().contains("another program"), "{error}");
    mods.apply(
        &game,
        ModApplyOptions {
            force: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(6));
    let report = integrity::check(&game, IntegrityOptions::default(), none).unwrap();
    assert_eq!(report.files[0].condition, Condition::Mods);
    // Restoring the originals now gives the unpatched game.
    mods.unapply(&game, false).unwrap();
    let mut now = snapshot(root);
    now.retain(|path, _| !path.starts_with("_toolkit/"));
    assert_eq!(now, pristine);
}

// ------------------------------------------- added resources and new streams

const PROPS: &str = "gf2/doctor/props";

fn new_stream_def(name: &str, hash: u32, with_parent: bool) -> NewStream {
    NewStream {
        name: name.into(),
        guid: format!("{hash:08x}{}", "0".repeat(24)),
        hash,
        parent: LEVEL.into(),
        with_parent,
        auto_load: false,
        tocs: vec!["gf2/level.toc".into()],
        toc_parents: Default::default(),
        label: String::new(),
    }
}

fn added(stream: &str, tag: &[u8], id: u32, data: &[u8]) -> NewResourceEdit {
    let mut header = crate::workspace::tests::header(tag, [id; 4]);
    let defaults = crate::create::type_defaults(header.type_id);
    header.mem_policy = defaults.mem_policy;
    header.alignment = defaults.alignment;
    NewResourceEdit {
        stream: stream.into(),
        header,
        data: data.to_vec(),
        storage: StorageChoice::Keep,
        before: None,
    }
}

/// A workspace in `dir` that creates `streams` and adds `resources`.
fn adding_workspace(
    game: &GameInstance,
    dir: &Path,
    streams: Vec<NewStream>,
    resources: Vec<NewResourceEdit>,
) -> Workspace {
    let mut ws = Workspace::create(dir, game).unwrap();
    for stream in streams {
        ws.add_stream(game, stream).unwrap();
    }
    if !resources.is_empty() {
        ws.add_resources(game, "add", &resources).unwrap();
    }
    ws
}

/// Builds a mod package from an adding workspace and returns its path.
fn build_adding_mod(
    game: &GameInstance,
    out_dir: &Path,
    id: &str,
    streams: Vec<NewStream>,
    resources: Vec<NewResourceEdit>,
) -> PathBuf {
    let ws = adding_workspace(game, &out_dir.join(format!("ws-{id}")), streams, resources);
    let out = out_dir.join(format!("{id}.zip"));
    build_from_workspace(&ws, &info(id), None, None, &out).unwrap();
    out
}

/// Writes a package for `manifest` whose payloads are among `data`.
fn write_mod(path: &Path, manifest: &ModManifest, data: &[Vec<u8>]) {
    write_package(path, manifest, None, |blob| {
        Ok(data
            .iter()
            .find(|d| Blob::of(d) == *blob)
            .expect("payload given")
            .clone())
    })
    .unwrap();
}

#[test]
fn version_2_manifests_round_trip_and_version_1_still_reads() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut first = added(LEVEL, b"metamodel", 0x1234, b"before the mesh");
    first.before = Some(key(&game, LEVEL, MESH));
    let ws = adding_workspace(
        &game,
        &temp.path().join("ws"),
        vec![new_stream_def(PROPS, 0x0777_0000, true)],
        vec![first, added(PROPS, b"mesh", 0x5678, &[5u8; 64])],
    );
    let manifest = manifest_from_workspace(&ws, &old_info("adds"), None).unwrap();
    assert_eq!(manifest.format_version, 2);
    assert_eq!(manifest.added().count(), 2);
    assert_eq!(manifest.streams.len(), 1);
    assert_eq!(manifest.streams(), [PROPS, LEVEL]);
    let json = manifest.to_json().unwrap();
    let text = String::from_utf8(json.clone()).unwrap();
    assert!(text.contains("\"added\"") && text.contains("\"mem_policy\""));
    assert!(text.contains("\"with_parent\": true"));
    assert_eq!(ModManifest::parse(&json).unwrap(), manifest);

    // Selecting only the resource of the new stream takes the stream along.
    let only = [key_of(&manifest, PROPS)];
    let part = manifest_from_workspace(&ws, &old_info("part"), Some(&only)).unwrap();
    assert_eq!(part.resources.len(), 1);
    assert_eq!(part.streams.len(), 1);
    // A mod that only replaces is still written as version 1, without new fields.
    let replacing = workspace_with(&game, &temp.path().join("ws1"), vec![(MESH, mesh(1))]);
    let v1 = manifest_from_workspace(&replacing, &old_info("v1"), None).unwrap();
    assert_eq!(v1.format_version, 1);
    let text = String::from_utf8(v1.to_json().unwrap()).unwrap();
    assert!(
        !text.contains("added") && !text.contains("streams"),
        "{text}"
    );
    // A version 1 manifest as the previous program wrote it.
    let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
    old.as_object_mut().unwrap().remove("converted_from");
    assert_eq!(ModManifest::parse(old.to_string().as_bytes()).unwrap(), v1);
    // Version 1 cannot carry added resources.
    let mut stamped = manifest.clone();
    stamped.format_version = 1;
    let error = stamped.validate().unwrap_err().to_string();
    assert!(error.contains("version 2 is needed"), "{error}");
}

fn key_of(manifest: &ModManifest, stream: &str) -> ResourceKey {
    manifest
        .resources
        .iter()
        .find(|r| r.key.stream == stream)
        .unwrap()
        .key
        .clone()
}

#[test]
fn adding_mods_install_apply_and_restore_byte_for_byte() {
    for with_parent in [false, true] {
        let (dir, game) = fake_game();
        let root = dir.path();
        let pristine = snapshot(root);
        let temp = tempfile::tempdir().unwrap();
        let mut first = added(LEVEL, b"metamodel", 0x1234, b"before the mesh");
        first.before = Some(key(&game, LEVEL, MESH));
        let table = strings(["New", "Stream"]);
        let path = build_adding_mod(
            &game,
            temp.path(),
            "adds",
            vec![new_stream_def(PROPS, 0x0777_0000, with_parent)],
            vec![
                first,
                added(PROPS, b"lh2", 0xAA, &table),
                added(PROPS, b"mesh", 0xBB, &[5u8; 1000]),
            ],
        );
        let mut mods = ModManager::open(&game).unwrap();
        let report = mods.install_file(&game, &path, true).unwrap();
        assert_eq!(
            (report.resources, report.added, report.new_streams),
            (3, 3, 1)
        );
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        assert_eq!(
            snapshot(root),
            pristine,
            "installing does not touch the game"
        );
        assert!(mods.clashes(true).is_empty());

        mods.apply(&game, ModApplyOptions::default()).unwrap();
        let status = mods.status(&game).unwrap();
        assert!(status.streams.iter().all(|s| s.up_to_date), "{status:?}");
        let mut held = mods.held_streams(&game).unwrap();
        held.sort();
        assert_eq!(held, [PROPS, LEVEL]);
        // The level has the metamodel before the mesh; the new stream its two resources.
        let level = game.open_stream(stream(&game, LEVEL)).unwrap();
        assert_eq!(level.resource_data(MESH).unwrap(), b"before the mesh");
        assert_eq!(level.layout().resources[MESH].header.ids, [0x1234; 4]);
        assert_eq!(
            toc_size(root, LEVEL) as u64,
            level.layout().total_data_size()
        );
        drop(level);
        let created = fs::read(root.join("gf2/doctor/props.str")).unwrap();
        let layout = crate::container::ustream::StreamLayout::parse(&created).unwrap();
        assert_eq!(layout.resources.len(), 2);
        assert_eq!(layout.resources[0].header.ids, [0xAA; 4]);
        let toc = crate::toc::Toc::parse(&fs::read(root.join("gf2/level.toc")).unwrap()).unwrap();
        let entry = toc.find_file(PROPS).unwrap();
        assert_eq!(toc.file_name(entry).hash, 0x0777_0000);
        assert_eq!(toc.files[entry].data_size as u64, layout.total_data_size());
        let flags = if with_parent {
            crate::toc::FLAGS_PARENTED
        } else {
            crate::toc::FLAGS_REQUESTED
        };
        assert_eq!(toc.files[entry].flags, flags);

        // The integrity check names the mod manager for the created stream too.
        let none = |_: usize, _: usize| {};
        let game_now = GameInstance::open(root).unwrap();
        let report = integrity::check(&game_now, IntegrityOptions::default(), none).unwrap();
        let condition = |rel: &str| {
            report
                .files
                .iter()
                .find(|f| f.rel_path == rel)
                .unwrap()
                .condition
        };
        assert_eq!(condition("gf2/doctor/props.str"), Condition::Mods);
        assert_eq!(condition("gf2/level.toc"), Condition::Mods);
        // Checking again with the created stream in the game is still clean.
        assert!(mods.check(&game_now).unwrap().is_empty());
        mods.apply(&game_now, ModApplyOptions::default()).unwrap();

        // Unapply, apply, disable and uninstall all return the exact originals.
        mods.unapply(&game_now, false).unwrap();
        assert_eq!(snapshot(root), pristine);
        mods.apply(&game_now, ModApplyOptions::default()).unwrap();
        assert_ne!(snapshot(root), pristine);
        mods.set_enabled("adds", false).unwrap();
        let game_now = GameInstance::open(root).unwrap();
        mods.apply(&game_now, ModApplyOptions::default()).unwrap();
        assert_eq!(snapshot(root), pristine);
        mods.set_enabled("adds", true).unwrap();
        mods.apply(&game_now, ModApplyOptions::default()).unwrap();
        mods.uninstall("adds").unwrap();
        let game_now = GameInstance::open(root).unwrap();
        mods.apply(&game_now, ModApplyOptions::default()).unwrap();
        assert_eq!(snapshot(root), pristine);
        assert!(!mods.has_written());

        // Exported again, the installed mod is the same package content.
        let mut mods = ModManager::open(&game).unwrap();
        mods.install_file(&game, &path, true).unwrap();
        let exported = temp.path().join("exported.zip");
        mods.export("adds", &exported).unwrap();
        let archive = ModArchive::open(&exported).unwrap();
        assert_eq!(
            *archive.manifest(),
            ModArchive::open(&path).unwrap().manifest().clone()
        );
    }
}

#[test]
fn clashes_between_adding_mods_are_found_and_stop_applying() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let pristine = snapshot(root);
    let temp = tempfile::tempdir().unwrap();
    let t = temp.path();
    let a = build_adding_mod(
        &game,
        t,
        "a",
        vec![new_stream_def(PROPS, 0x0777_0000, false)],
        vec![
            added(PROPS, b"mesh", 0x1111, &[1u8; 100]),
            added(LEVEL, b"lua", 0x2222, b"lua of a"),
        ],
    );
    // The same stream, defined the same way (another label), with another resource.
    let mut same = new_stream_def(PROPS, 0x0777_0000, false);
    same.label = "Other label".into();
    let b = build_adding_mod(
        &game,
        t,
        "b",
        vec![same],
        vec![added(PROPS, b"mesh", 0x3333, &[3u8; 100])],
    );
    let c = build_adding_mod(
        &game,
        t,
        "c",
        vec![new_stream_def(PROPS, 0x0888_0000, true)],
        vec![],
    );
    let d = build_adding_mod(
        &game,
        t,
        "d",
        vec![new_stream_def("gf2/doctor/other", 0x0777_0000, false)],
        vec![],
    );
    let e = build_adding_mod(
        &game,
        t,
        "e",
        vec![],
        vec![added(TEXT, b"lua", 0x2222, b"other")],
    );
    let e_same = build_adding_mod(
        &game,
        t,
        "e-same",
        vec![],
        vec![added(TEXT, b"lua", 0x2222, b"lua of a")],
    );
    let f = build_mod(&game, t, "f", vec![(MESH, mesh(4))]);

    let mut mods = ModManager::open(&game).unwrap();
    for path in [&a, &b, &c, &d, &e, &e_same, &f] {
        mods.install_file(&game, path, false).unwrap();
    }
    let ids = |ids: &[&str], mods: &mut ModManager| {
        for m in ["a", "b", "c", "d", "e", "e-same", "f"] {
            mods.set_enabled(m, ids.contains(&m)).unwrap();
        }
    };
    let fatal = |mods: &ModManager| -> Vec<String> {
        mods.clashes(true)
            .iter()
            .filter(|c| c.is_fatal())
            .map(Clash::describe)
            .collect()
    };

    // a and b: the same stream defined alike holds the resources of both.
    ids(&["a", "b"], &mut mods);
    let clashes = mods.clashes(true);
    assert!(
        matches!(
            &clashes[..],
            [Clash::Stream {
                same_definition: true,
                ..
            }]
        ),
        "{clashes:?}"
    );
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    let created = fs::read(root.join("gf2/doctor/props.str")).unwrap();
    let layout = crate::container::ustream::StreamLayout::parse(&created).unwrap();
    let ids_in: Vec<[u32; 4]> = layout.resources.iter().map(|r| r.header.ids).collect();
    assert_eq!(ids_in, [[0x1111; 4], [0x3333; 4]]);

    // a and c: the same name, another hash and parenting.
    ids(&["a", "c"], &mut mods);
    assert_eq!(fatal(&mods).len(), 1, "{:?}", mods.clashes(true));
    assert!(fatal(&mods)[0].contains("created differently"));
    let error = mods.apply(&game, ModApplyOptions::default()).unwrap_err();
    assert!(
        error.to_string().contains("cannot be applied together"),
        "{error}"
    );
    // a and d: two streams, one hash.
    ids(&["a", "d"], &mut mods);
    assert!(fatal(&mods)[0].contains("same hash"), "{:?}", fatal(&mods));
    assert!(mods.apply(&game, ModApplyOptions::default()).is_err());
    // a and e: one GUID added with other data; with the same data it is shared.
    ids(&["a", "e"], &mut mods);
    assert!(
        fatal(&mods)[0].contains("different data"),
        "{:?}",
        fatal(&mods)
    );
    assert!(mods.apply(&game, ModApplyOptions::default()).is_err());
    ids(&["a", "e-same"], &mut mods);
    assert!(fatal(&mods).is_empty());
    assert!(matches!(
        &mods.clashes(true)[..],
        [Clash::Guid {
            same_data: true,
            ..
        }]
    ));
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    // a adds to the level, f replaces the mesh of the level: both are written.
    ids(&["a", "f"], &mut mods);
    let clashes = mods.clashes(true);
    assert!(
        matches!(&clashes[..], [Clash::SharedStream { stream, adding, replacing }]
            if stream == LEVEL && adding == &["a"] && replacing == &["f"]),
        "{clashes:?}"
    );
    assert!(!clashes[0].is_fatal());
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    let level = game.open_stream(stream(&game, LEVEL)).unwrap();
    assert_eq!(level.resource_data(MESH).unwrap(), mesh(4));
    assert!(
        level
            .layout()
            .resources
            .iter()
            .any(|r| r.header.ids == [0x2222; 4])
    );
    drop(level);
    // All clashes of the installed mods, enabled or not.
    assert!(mods.clashes(false).len() >= 4);

    ids(&[], &mut mods);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(snapshot(root), pristine);
}

#[test]
fn adding_mods_that_do_not_fit_the_game_are_refused() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let pristine = snapshot(root);
    let temp = tempfile::tempdir().unwrap();
    let t = temp.path();
    let creator = build_adding_mod(
        &game,
        t,
        "creator",
        vec![new_stream_def(PROPS, 0x0777_0000, false)],
        vec![added(PROPS, b"mesh", 0x1111, &[1u8; 100])],
    );
    let base = manifest_from_workspace(
        &adding_workspace(
            &game,
            &t.join("ws-base"),
            vec![new_stream_def("gf2/doctor/x", 0x0999_0000, false)],
            vec![added(LEVEL, b"lua", 0x4444, b"lua")],
        ),
        &info("misfit"),
        None,
    )
    .unwrap();
    let lua = [b"lua".to_vec()];
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &creator, true).unwrap();
    let mut install = |manifest: ModManifest, data: &[Vec<u8>]| -> Vec<Problem> {
        let path = t.join(format!("{}.zip", manifest.id));
        write_mod(&path, &manifest, data);
        let report = mods.install_file(&game, &path, true).unwrap();
        let problems = report.issues.into_iter().map(|i| i.problem).collect();
        mods.uninstall(&manifest.id).unwrap();
        problems
    };
    assert_eq!(install(base.clone(), &lua), []);

    // The added resource is already in the stream.
    let mut m = base.clone();
    m.resources[0].key.ids = [3; 4];
    m.resources[0].key.type_id = crate::hash::sdbm(b"mesh");
    assert_eq!(install(m, &lua), [Problem::ResourceExists]);
    // Its GUID belongs to the string table of the level, with other data.
    let mut m = base.clone();
    m.resources[0].key.ids = [9; 4];
    let problems = install(m.clone(), &lua);
    assert!(
        matches!(&problems[..], [Problem::GuidInUse { other }] if other == &key(&game, LEVEL, STRINGS)),
        "{problems:?}"
    );
    // With the same data the game shares the resource: fine.
    let table = game_data(&game, LEVEL, STRINGS);
    m.resources[0].key.stream = TEXT.into();
    m.resources[0].payload = Blob::of(&table);
    assert_eq!(install(m, &[table]), []);
    // Placed before a resource that is not there: added at the end.
    let mut m = base.clone();
    let missing = ResourceKey {
        ids: [0x77; 4],
        ..key(&game, LEVEL, MESH)
    };
    m.resources[0].added.as_mut().unwrap().before = Some(missing.clone());
    assert_eq!(
        install(m, &lua),
        [Problem::AnchorMissing { before: missing }]
    );
    // An added resource in a stream that is neither in the game nor new.
    let mut m = base.clone();
    m.resources[0].key.stream = "gf2/nowhere".into();
    assert_eq!(install(m, &lua), [Problem::StreamMissing]);
    // A replacement in the stream another mod creates.
    let mut m = base.clone();
    m.resources[0].key.stream = PROPS.into();
    m.resources[0].added = None;
    m.resources[0].original = Blob::of(b"old");
    assert_eq!(
        install(m, &lua),
        [Problem::InNewStream {
            creator: "creator".into()
        }]
    );
    // New streams: a name of the game, a hash of the table, a missing table or parent.
    let mut m = base.clone();
    m.streams[0].name = TEXT.into();
    assert_eq!(install(m, &lua), [Problem::StreamExists]);
    let mut m = base.clone();
    m.streams[0].hash = 0x100;
    assert_eq!(
        install(m, &lua),
        [Problem::StreamHashUsed {
            toc: "gf2/level.toc".into()
        }]
    );
    let mut m = base.clone();
    m.streams[0].tocs = vec!["gf2/missing.toc".into()];
    assert_eq!(
        install(m, &lua),
        [Problem::TocMissing {
            toc: "gf2/missing.toc".into()
        }]
    );
    let mut m = base.clone();
    m.streams[0].parent = "gf2/nothere".into();
    assert_eq!(
        install(m, &lua),
        [Problem::ParentMissing {
            toc: "gf2/level.toc".into(),
            parent: "gf2/nothere".into()
        }]
    );

    // A fatal misfit stops applying even with --ignore-compatibility; a
    // missing anchor does not stop it.
    let mut m = base.clone();
    m.resources[0].key.ids = [9; 4];
    let path = t.join("guid.zip");
    write_mod(&path, &m, &lua);
    mods.install_file(&game, &path, true).unwrap();
    let error = mods
        .apply(
            &game,
            ModApplyOptions {
                ignore_compatibility: true,
                force: false,
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains("already used by"), "{error}");
    mods.uninstall("misfit").unwrap();
    let mut m = base.clone();
    m.resources[0].added.as_mut().unwrap().before = Some(ResourceKey {
        ids: [0x77; 4],
        ..key(&game, LEVEL, MESH)
    });
    let path = t.join("anchor.zip");
    write_mod(&path, &m, &lua);
    mods.install_file(&game, &path, true).unwrap();
    let report = mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("added at the end")),
        "{:?}",
        report.warnings
    );
    let level = game.open_stream(stream(&game, LEVEL)).unwrap();
    let last = level.layout().resources.len() - 1;
    assert_eq!(level.layout().resources[last].header.ids, [0x4444; 4]);
    drop(level);
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(root), pristine);
}

#[test]
fn malicious_version_2_manifests_are_refused() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut first = added(LEVEL, b"metamodel", 0x1234, b"m");
    first.before = Some(key(&game, LEVEL, MESH));
    let ws = adding_workspace(
        &game,
        &temp.path().join("ws"),
        vec![new_stream_def(PROPS, 0x0777_0000, true)],
        vec![first, added(PROPS, b"mesh", 0x5678, &[5u8; 64])],
    );
    let good = manifest_from_workspace(&ws, &info("good"), None).unwrap();
    good.validate().unwrap();
    let level_added = good
        .resources
        .iter()
        .position(|r| r.key.stream == LEVEL)
        .unwrap();
    let props_added = 1 - level_added;

    let mut cases: Vec<(&str, ModManifest)> = Vec::new();
    for name in [
        "../evil",
        "gf2/../../etc/x",
        "/abs/x",
        "gf2\\x",
        "gf2/X",
        "gf2//x",
        "gf2/./x",
        "_doctor_toolkit/mods/x",
        "_toolkit/backups/x",
        "gf2/con",
        "gf2/aux.x",
        "gf2/x.",
        "c:/x",
        "gf2/x y",
        "",
    ] {
        let mut m = good.clone();
        m.streams[0].name = name.into();
        m.resources[props_added].key.stream = name.into();
        cases.push(("new stream name", m));
    }
    for toc in [
        "../x.toc",
        "gf2/level.str",
        "/gf2/level.toc",
        "gf2\\level.toc",
        "",
    ] {
        let mut m = good.clone();
        m.streams[0].tocs = vec![toc.into()];
        cases.push(("table of contents", m));
    }
    let mut m = good.clone();
    m.streams[0].tocs = vec!["gf2/level.toc".into(); 2];
    cases.push(("repeated", m));
    let mut m = good.clone();
    m.streams[0].tocs = (0..65).map(|i| format!("gf2/t{i}.toc")).collect();
    cases.push(("1 to 64", m));
    let mut m = good.clone();
    m.streams[0].tocs.clear();
    cases.push(("1 to 64", m));
    let mut m = good.clone();
    m.streams[0].hash = 0;
    cases.push(("zero or repeated hash", m));
    let mut m = good.clone();
    let mut twin = m.streams[0].clone();
    twin.name = "gf2/doctor/twin".into();
    m.streams.push(twin);
    cases.push(("zero or repeated hash", m));
    let mut m = good.clone();
    m.streams.push(m.streams[0].clone());
    cases.push(("listed twice", m));
    let mut m = good.clone();
    m.streams[0].guid = "zz".into();
    cases.push(("32 hexadecimal", m));
    let mut m = good.clone();
    m.streams[0].parent = "../x".into();
    cases.push(("bad parent", m));
    let mut m = good.clone();
    m.streams[0].parent = PROPS.into();
    cases.push(("bad parent", m));
    let mut m = good.clone();
    m.streams[0]
        .toc_parents
        .insert("gf2/other.toc".into(), LEVEL.into());
    cases.push(("bad parent", m));
    let mut m = good.clone();
    let mut child = m.streams[0].clone();
    child.name = "gf2/doctor/child".into();
    child.hash = 0x0777_0001;
    child.parent = PROPS.into();
    m.streams.push(child);
    cases.push(("another new stream", m));
    let mut m = good.clone();
    m.resources[level_added].original = Blob::of(b"x");
    cases.push(("`original` must be empty", m));
    for alignment in [0, 3, 0x2_0000] {
        let mut m = good.clone();
        m.resources[level_added].added.as_mut().unwrap().alignment = alignment;
        cases.push(("power of two", m));
    }
    let mut m = good.clone();
    m.resources[level_added].added.as_mut().unwrap().before = Some(ResourceKey {
        stream: TEXT.into(),
        ..key(&game, LEVEL, MESH)
    });
    cases.push(("bad place", m));
    let mut m = good.clone();
    m.resources[props_added].added.as_mut().unwrap().before = Some(key(&game, LEVEL, MESH));
    cases.push(("cannot be placed", m));
    let mut m = good.clone();
    m.resources[props_added].added = None;
    m.resources[props_added].original = Blob::of(b"x");
    cases.push(("only added resources", m));
    let mut m = good.clone();
    let mut copy = m.resources[props_added].clone();
    copy.key.type_id = crate::hash::sdbm(b"lua");
    copy.payload = Blob::of(b"other");
    m.resources.push(copy);
    cases.push(("same GUID with different data", m));
    let mut m = good.clone();
    m.streams = (0..=MAX_NEW_STREAMS)
        .map(|i| new_stream_def(&format!("gf2/s{i}"), i as u32 + 1, false))
        .collect();
    cases.push(("new streams; at most", m));
    let mut m = good.clone();
    m.streams[0].label = "a\u{1b}[31m".into();
    cases.push(("control", m));
    for (expected, manifest) in cases {
        let error = manifest.validate().unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
        // Parsing refuses the same JSON.
        let json = manifest.to_json().unwrap();
        assert!(ModManifest::parse(&json).is_err(), "{expected}");
    }
    // Unknown fields of a later minor change are ignored, as in version 1.
    let mut json: serde_json::Value = serde_json::from_slice(&good.to_json().unwrap()).unwrap();
    json["streams"][0]["future"] = 1.into();
    ModManifest::parse(json.to_string().as_bytes()).unwrap();
}

// ------------------------------------------------- foreign files, interrupted writes

/// NVIDIA's shader cache in the game folder: `GLCache/<hash>/<hash>/*.toc`
/// starting with `CDVN`, and the same kind of file in a folder that is not
/// skipped by name.
fn add_driver_cache(root: &Path) {
    let cdvn = [&b"CDVN"[..], &[0, 0, 3, 0], &[0xC8; 24]].concat();
    let cache = root.join("GLCache/a5006eb268eeda1b/1271864ec7dbc5c8");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("483ab422c6120620.toc"), &cdvn).unwrap();
    fs::write(cache.join("483ab422c6120620.bin"), [0u8; 32]).unwrap();
    fs::create_dir_all(root.join("gf2/cache")).unwrap();
    fs::write(root.join("gf2/cache/x.toc"), &cdvn).unwrap();
}

/// A mesh of another size than the original, so the tables of contents change too.
fn bigger_mesh(byte: u8) -> Vec<u8> {
    vec![byte; 500]
}

/// Every file below `dir` of the game, relative to it.
fn files_below(root: &Path, dir: &str) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            let rel = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if entry.path().is_dir() {
                walk(&entry.path(), &rel, out);
            } else {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join(dir), "", &mut out);
    out.sort();
    out
}

fn level_size_matches_toc(root: &Path) -> bool {
    let level = fs::read(root.join("gf2/level.str")).unwrap();
    toc_size(root, LEVEL) as u64
        == crate::container::ustream::StreamLayout::parse(&level)
            .unwrap()
            .total_data_size()
}

#[test]
fn foreign_toc_files_do_not_stop_writing_mods() {
    let (dir, _) = fake_game();
    let root = dir.path();
    add_driver_cache(root);
    let game = GameInstance::open(root).unwrap();
    assert_eq!(game.tocs().len(), 1);
    assert_eq!(game.skipped().len(), 1, "{:?}", game.skipped());
    let (_, errors) = game.build_index(|_| {});
    assert!(errors.is_empty());
    let pristine = snapshot(root);

    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, bigger_mesh(1))]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, MESH), bigger_mesh(1));
    assert!(level_size_matches_toc(root));
    assert!(mods.interrupted(&game).unwrap().is_empty());
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(root), pristine, "the cache is never touched");
}

#[test]
fn a_failed_write_puts_every_file_back() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let pristine = snapshot(root);
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, bigger_mesh(1))]);
    let b = build_mod(
        &game,
        temp.path(),
        "b",
        vec![(MESH, mesh(2)), (STRINGS, strings(["B", "b"]))],
    );
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    let applied = manager::applied_path(root);

    // The level stream and its table of contents are written: fail before
    // the first and between the two.
    for after in [0, 1] {
        crate::game::FAIL_WRITE_AFTER.set(Some(after));
        let result = mods.apply(&game, ModApplyOptions::default());
        crate::game::FAIL_WRITE_AFTER.set(None);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("nothing is changed"), "{error}");
        assert_eq!(snapshot(root), pristine, "failing after {after} file(s)");
        assert_eq!(Deployment::load(&applied).unwrap(), Deployment::default());
        assert!(!mods.has_written());
        assert!(files_below(root, crate::game::BACKUP_DIR).is_empty());
        assert!(!root.join(crate::game::UNDO_DIR).exists());
    }

    // From a game with mods in it, a failed write goes back to that game.
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    let with_a = snapshot(root);
    let record = Deployment::load(&applied).unwrap();
    let backups = files_below(root, crate::game::BACKUP_DIR);
    assert_eq!(backups, ["gf2/level.str", "gf2/level.toc"]);
    mods.install_file(&game, &b, true).unwrap();
    crate::game::FAIL_WRITE_AFTER.set(Some(1));
    let result = mods.apply(&game, ModApplyOptions::default());
    crate::game::FAIL_WRITE_AFTER.set(None);
    assert!(result.is_err());
    assert_eq!(snapshot(root), with_a);
    assert_eq!(Deployment::load(&applied).unwrap(), record);
    assert_eq!(files_below(root, crate::game::BACKUP_DIR), backups);
    assert_eq!(
        mods.status(&game).unwrap().streams[0].state,
        StreamState::Applied
    );

    // Nothing is left behind: the next write works, and restoring is exact.
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, STRINGS), strings(["B", "b"]));
    assert!(level_size_matches_toc(root));
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(root), pristine);
}

/// Leaves the game as a write that stopped after the stream was replaced and
/// before the tables of contents were: the record notes the file about to
/// be written, the stream holds it, the table still has the original size,
/// the backup of the stream is there. Returns the original stream.
fn interrupt_like_a_crash(root: &Path, game: &GameInstance, mods: &mut ModManager) -> Vec<u8> {
    let original_level = fs::read(root.join("gf2/level.str")).unwrap();
    let original_toc = fs::read(root.join("gf2/level.toc")).unwrap();
    mods.apply(game, ModApplyOptions::default()).unwrap();
    let written = fs::read(root.join("gf2/level.str")).unwrap();
    assert_ne!(fs::read(root.join("gf2/level.toc")).unwrap(), original_toc);
    fs::write(root.join("gf2/level.toc"), &original_toc).unwrap();
    fs::remove_file(root.join(crate::game::BACKUP_DIR).join("gf2/level.toc")).unwrap();
    let original = FileStamp::of_data(&original_level);
    let mut record = Deployment::default();
    record.streams.insert(
        LEVEL.to_owned(),
        AppliedStream {
            path: "gf2/level.str".to_owned(),
            original: original.clone(),
            written: original,
            in_flight: Some(FileStamp::of_data(&written)),
            resources: Default::default(),
            data_size: None,
            new_stream: None,
        },
    );
    record.save(&manager::applied_path(root)).unwrap();
    original_level
}

#[test]
fn restore_originals_mends_an_interrupted_write() {
    let (dir, _) = fake_game();
    let root = dir.path();
    add_driver_cache(root);
    let game = GameInstance::open(root).unwrap();
    let pristine = snapshot(root);
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, bigger_mesh(1))]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    let original_level = interrupt_like_a_crash(root, &game, &mut mods);
    assert!(!level_size_matches_toc(root));

    // Seen on opening, by the manager and for the editor.
    let mut mods = ModManager::open(&game).unwrap();
    assert_eq!(mods.interrupted(&game).unwrap(), [LEVEL]);
    assert_eq!(
        interrupted_writes(&game).unwrap(),
        [(WriteOwner::ModManager, vec![LEVEL.to_owned()])]
    );
    assert!(mods.has_written());
    assert!(!mods.status(&game).unwrap().streams[0].up_to_date);
    // The workspace does not write over it.
    assert!(ensure_mods_not_in_game(&game).is_err());

    // Restore originals puts the stream back byte for byte.
    let report = mods.unapply(&game, false).unwrap();
    assert_eq!(report.streams, [(LEVEL.to_owned(), StreamAction::Restored)]);
    assert_eq!(
        fs::read(root.join("gf2/level.str")).unwrap(),
        original_level
    );
    assert_eq!(snapshot(root), pristine);
    assert!(mods.interrupted(&game).unwrap().is_empty());
    assert!(interrupted_writes(&game).unwrap().is_empty());
    assert_eq!(
        Deployment::load(&manager::applied_path(root)).unwrap(),
        Deployment::default()
    );

    // Writing the mods anew from there works as well.
    interrupt_like_a_crash(root, &game, &mut mods);
    let mut mods = ModManager::open(&game).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(mods.interrupted(&game).unwrap().is_empty());
    assert!(level_size_matches_toc(root));
}

#[test]
fn restore_originals_does_not_need_the_tables_of_contents() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, bigger_mesh(1))]);
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &a, true).unwrap();
    let original_level = interrupt_like_a_crash(root, &game, &mut mods);
    // A table of contents that cannot be read any more.
    let mut broken = crate::toc::MAGIC.to_le_bytes().to_vec();
    broken.extend_from_slice(&[0xFF; 12]);
    fs::write(root.join("gf2/level.toc"), &broken).unwrap();
    let game = GameInstance::open(root).unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    // Writing refuses before touching anything.
    let before = snapshot(root);
    assert!(mods.apply(&game, ModApplyOptions::default()).is_err());
    assert_eq!(snapshot(root), before);
    assert_eq!(mods.interrupted(&game).unwrap(), [LEVEL]);
    // Restoring goes through and says what it left.
    let report = mods.unapply(&game, false).unwrap();
    assert_eq!(
        fs::read(root.join("gf2/level.str")).unwrap(),
        original_level
    );
    assert_eq!(fs::read(root.join("gf2/level.toc")).unwrap(), broken);
    assert!(
        report.warnings.iter().any(|w| w.contains("gf2/level.toc")),
        "{:?}",
        report.warnings
    );
    assert!(mods.interrupted(&game).unwrap().is_empty());
    assert!(!mods.has_written());
}

/// A mod made on one edition of the game installs and writes on another
/// (here a game whose executable is not a known build, as the retail DVD
/// 1.0.764.0 is for a mod made on 1.0.789.0): only a note says so, the
/// resources are checked one by one.
#[test]
fn a_mod_of_another_edition_is_only_noted() {
    assert_eq!(
        crate::edition::edition_name(
            46_079_728,
            "a5632356c94a270dab518e0e1fa569ad40fd6520c1013cf99b023e95252ad338"
        ),
        Some("PC 1.0.764.0, retail DVD (build of 2009-01-27)")
    );
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let data = bigger_mesh(4);
    let mut manifest = manifest_for(&game, &data);
    manifest.id = "other-edition".into();
    manifest.game.executable_size = Some(13_840_384);
    manifest.game.executable_sha256 =
        Some("31f579a80cfd14f42c0379bbfa5b5b7f151bb06ec5163593023ab5002b1f1286".into());
    let path = temp.path().join("other.zip");
    write_mod(&path, &manifest, std::slice::from_ref(&data));
    let mut mods = ModManager::open(&game).unwrap();
    let report = mods.install_file(&game, &path, true).unwrap();
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("another edition") && w.contains("PC 1.0.789.0")),
        "{:?}",
        report.warnings
    );
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(game_data(&game, LEVEL, MESH), data);
}

// ------------------------------------------- format version 3: relations

/// Metadata of a mod of format version 3 with `relations`.
fn v3_info(id: &str, version: &str, relations: Relations) -> ModInfo {
    ModInfo {
        version: version.to_owned(),
        relations,
        ..info(id)
    }
}

/// Builds a mod of format version 3 with the given edits of `gf2/level`.
fn build_v3(
    game: &GameInstance,
    out_dir: &Path,
    info: &ModInfo,
    edits: Vec<(usize, Vec<u8>)>,
) -> PathBuf {
    let ws = workspace_with(game, &out_dir.join(format!("ws-{}", info.id)), edits);
    let out = out_dir.join(format!("{}-{}.zip", info.id, info.version));
    build_from_workspace(&ws, info, None, None, &out).unwrap();
    out
}

fn depends(list: &[(&str, &str)]) -> Relations {
    Relations {
        depends: list
            .iter()
            .map(|(id, c)| ((*id).to_owned(), (*c).to_owned()))
            .collect(),
        ..Relations::default()
    }
}

fn ids(mods: &ModManager) -> Vec<&str> {
    mods.mods().iter().map(|m| m.id.as_str()).collect()
}

fn problems_of<'a>(issues: &'a [manager::CompatIssue], id: &str) -> Vec<&'a Problem> {
    issues
        .iter()
        .filter(|i| i.mod_id == id)
        .map(|i| &i.problem)
        .collect()
}

const V3_EXAMPLE: &str = r#"{
  "format": "doctor-toolkit-mod",
  "format_version": 3,
  "id": "nny-patch",
  "name": "New New York: night patch",
  "version": "1.2.0-beta",
  "author": "someone",
  "description": "A patch on top of New New York.",
  "game": {
    "profile": "The Godfather II (PC)",
    "editions": ["1.0.789.0"]
  },
  "requires_manager": ">=0.0.4",
  "depends": { "new-new-york": ">=1.1 <2" },
  "recommends": { "hd-textures": "*" },
  "incompatible": {
    "old-nights": { "versions": "<3", "reason": "changes the same lamps" },
    "dark-city": "^1.0"
  },
  "load_after": ["hd-textures"],
  "load_before": ["final-touches"],
  "resources": [
    {
      "key": "gf2/level:mesh:00000003.00000003.00000003.00000003",
      "payload": { "sha256": "1136e8cf83c904fc13a46e912fd92f662f54ade417080d502088065da68c5750", "size": 16 },
      "original": { "sha256": "5fa303d0c7487254f0382018cc70326c73b1bd5765336f040befefa47831e424", "size": 29 }
    }
  ]
}"#;

#[test]
fn version_3_manifests_parse_and_write_back() {
    let m = ModManifest::parse(V3_EXAMPLE.as_bytes()).unwrap();
    // The seed of the fuzzer is a valid manifest too.
    let seed = include_bytes!("../../../../fuzz/seeds/mod_manifest/manifest_v3.json");
    let seed = ModManifest::parse(seed).unwrap();
    assert_eq!(seed.incompatible["noversions"].versions, "*");
    assert_eq!(m.format_version, 3);
    assert_eq!(m.required_version(), 3);
    assert_eq!(m.semver().unwrap().to_string(), "1.2.0-beta");
    assert_eq!(m.game.editions, ["1.0.789.0"]);
    assert_eq!(m.depends["new-new-york"], ">=1.1 <2");
    assert_eq!(
        m.incompatible["old-nights"].reason,
        "changes the same lamps"
    );
    assert_eq!(m.incompatible["dark-city"].versions, "^1.0");
    assert!(m.incompatible["dark-city"].reason.is_empty());
    assert_eq!(m.load_after, ["hd-textures"]);
    assert!(m.warnings().is_empty(), "{:?}", m.warnings());
    let json = m.to_json().unwrap();
    let text = String::from_utf8(json.clone()).unwrap();
    // The short form stays short, the long one long.
    assert!(text.contains("\"dark-city\": \"^1.0\""), "{text}");
    assert!(
        text.contains("\"reason\": \"changes the same lamps\""),
        "{text}"
    );
    let again = ModManifest::parse(&json).unwrap();
    assert_eq!(again, m);
    assert_eq!(again.to_json().unwrap(), json);
    // An edition is also named by the full id of a known build.
    assert!(edition_matches("1.0.789.0-2009-10-05", "1.0.789.0"));
    assert!(!edition_matches("1.0.764.0", "1.0.789.0"));
    assert!(m.game.fits_edition(Some("1.0.789.0")));
    assert!(!m.game.fits_edition(Some("1.0.764.0")));
    assert!(!m.game.fits_edition(None));
    let mut any = m.game.clone();
    any.editions.clear();
    assert!(any.fits_edition(None));
    // An unknown edition is only a warning.
    let mut unknown = m.clone();
    unknown.game.editions.push("2.0.1.0".into());
    unknown.validate().unwrap();
    assert!(unknown.warnings()[0].contains("2.0.1.0"));
}

#[test]
fn version_2_manifests_are_written_back_byte_for_byte() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let ws = adding_workspace(
        &game,
        &temp.path().join("ws"),
        vec![new_stream_def(PROPS, 0x0777_0000, true)],
        vec![added(PROPS, b"mesh", 0x5678, &[5u8; 64])],
    );
    let v2 = manifest_from_workspace(&ws, &old_info("adds"), None).unwrap();
    assert_eq!(v2.format_version, 2);
    let json = v2.to_json().unwrap();
    let text = String::from_utf8(json.clone()).unwrap();
    for field in [
        "editions",
        "requires_manager",
        "depends",
        "recommends",
        "incompatible",
        "load_after",
        "load_before",
    ] {
        assert!(!text.contains(field), "{field}: {text}");
    }
    let parsed = ModManifest::parse(&json).unwrap();
    assert_eq!(parsed.to_json().unwrap(), json);
    // A version 2 mod keeps a free-text version and has no relations.
    let mut free: serde_json::Value = serde_json::from_slice(&json).unwrap();
    free["version"] = "beta two".into();
    let free = ModManifest::parse(free.to_string().as_bytes()).unwrap();
    assert!(free.semver().is_none());
    assert!(!free.has_relations());

    // Built by default, a mod is of version 3: it needs a mod manager that
    // reads it, not the newest one.
    let v3 = manifest_from_workspace(&ws, &info("adds"), None).unwrap();
    assert_eq!(v3.format_version, 3);
    assert_eq!(v3.requires_manager.as_deref(), Some(">=1.5.0"));
    assert_eq!(default_requires_manager(SHARED_VERSION, false), ">=1.6.0");
    let this = format!(">={}", version::manager_version());
    assert_eq!(default_requires_manager(NATIVE_VERSION, true), this);
    assert_eq!(default_requires_manager(FORMAT_VERSION + 1, false), this);
    // No edition is listed by default, even when the mod is made on a known
    // build: a mod of data fits any edition whose resources match.
    assert!(v3.game.editions.is_empty());
    let mut on_known = v3.clone();
    on_known.game.executable_size = Some(13_840_384);
    on_known.game.executable_sha256 =
        Some("31f579a80cfd14f42c0379bbfa5b5b7f151bb06ec5163593023ab5002b1f1286".into());
    on_known.set_relations(&Relations::default());
    assert!(on_known.game.editions.is_empty());
    assert_eq!(on_known.game.made_on_edition(), Some("1.0.789.0"));
    // A version 3 field in a version 2 manifest is refused.
    let mut stamped = v3.clone();
    stamped.format_version = 2;
    let error = stamped.validate().unwrap_err().to_string();
    assert!(error.contains("version 3 is needed"), "{error}");
    // A program that reads up to version 2 says to update.
    let mut newer: serde_json::Value = serde_json::from_slice(&v3.to_json().unwrap()).unwrap();
    newer["format_version"] = (FORMAT_VERSION + 1).into();
    let error = ModManifest::parse(newer.to_string().as_bytes()).unwrap_err();
    assert!(
        error.to_string().contains("Update Open Mod Manager"),
        "{error}"
    );
}

#[test]
fn version_3_manifests_with_bad_relations_are_refused() {
    let good = ModManifest::parse(V3_EXAMPLE.as_bytes()).unwrap();
    let mut cases: Vec<(&str, ModManifest)> = Vec::new();
    let mut m = good.clone();
    m.version = "one".into();
    cases.push(("`version`", m));
    let mut m = good.clone();
    m.version = "1.2.3.4".into();
    cases.push(("`version`", m));
    let mut m = good.clone();
    m.depends.insert("nny-patch".into(), "*".into());
    cases.push(("names the mod itself", m));
    let mut m = good.clone();
    m.load_after.push("nny-patch".into());
    cases.push(("names the mod itself", m));
    let mut m = good.clone();
    m.depends.insert("other".into(), ">=1,<2".into());
    cases.push(("not a version condition", m));
    let mut m = good.clone();
    m.depends.insert("Bad Id".into(), "*".into());
    cases.push(("bad mod id", m));
    let mut m = good.clone();
    m.recommends.insert("x".into(), "=>1".into());
    cases.push(("recommends.x", m));
    let mut m = good.clone();
    m.incompatible
        .insert("new-new-york".into(), Incompatible::default());
    cases.push(("both a dependency and incompatible", m));
    let mut m = good.clone();
    m.incompatible.get_mut("old-nights").unwrap().reason = "a\u{7}".into();
    cases.push(("control characters", m));
    let mut m = good.clone();
    m.load_before.push("hd-textures".into());
    cases.push(("both in `load_after` and in `load_before`", m));
    let mut m = good.clone();
    m.load_before.push("new-new-york".into());
    cases.push(("is a dependency", m));
    let mut m = good.clone();
    m.load_after.push("hd-textures".into());
    cases.push(("twice", m));
    let mut m = good.clone();
    m.game.editions.push("1.0.789.0".into());
    cases.push(("listed twice", m));
    let mut m = good.clone();
    m.game.editions.push("a b".into());
    cases.push(("bad edition", m));
    let mut m = good.clone();
    m.requires_manager = Some("newest".into());
    cases.push(("requires_manager", m));
    let mut m = good.clone();
    m.load_after = (0..300).map(|i| format!("m{i}")).collect();
    cases.push(("more than", m));
    for (expected, manifest) in cases {
        let error = manifest.validate().unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
    }
    // The JSON forms of `incompatible`.
    let mut json: serde_json::Value = serde_json::from_str(V3_EXAMPLE).unwrap();
    json["incompatible"]["dark-city"] = serde_json::json!({ "reason": "no versions given" });
    let m = ModManifest::parse(json.to_string().as_bytes()).unwrap();
    assert_eq!(m.incompatible["dark-city"].versions, "*");
    json["incompatible"]["dark-city"] = 7.into();
    assert!(ModManifest::parse(json.to_string().as_bytes()).is_err());
}

/// The heart of format version 3: a mod made on top of another one. The
/// base mod replaces the mesh and creates a stream; the patch, made in a
/// workspace on the game with the base mod written, changes the mesh
/// again, replaces a resource of the created stream and adds one to it.
/// The patch depends on the base (filled in by itself), is checked
/// against the game with the base applied, and installing, applying and
/// taking out give the exact files.
#[test]
fn a_patch_on_top_of_a_mod_installs_applies_and_restores_byte_for_byte() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let pristine = snapshot(root);
    let temp = tempfile::tempdir().unwrap();

    // The base mod: version 1.1.
    let ws = adding_workspace(
        &game,
        &temp.path().join("ws-base"),
        vec![new_stream_def(PROPS, 0x0777_0000, true)],
        vec![added(PROPS, b"mesh", 0xBB, &[5u8; 1000])],
    );
    let mut ws = ws;
    ws.set_resources(&game, "edit", stream(&game, LEVEL), &[edit(MESH, mesh(1))])
        .unwrap();
    let base_path = temp.path().join("base.zip");
    build_from_workspace(
        &ws,
        &v3_info("base", "1.1", Relations::default()),
        None,
        None,
        &base_path,
    )
    .unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &base_path, true).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    let with_base = snapshot(root);

    // The patch, made on the game with the base written.
    let game_now = GameInstance::open(root).unwrap();
    let mut patch_ws = Workspace::create(temp.path().join("ws-patch"), &game_now).unwrap();
    patch_ws
        .set_resources(
            &game_now,
            "edit",
            stream(&game_now, LEVEL),
            &[edit(MESH, mesh(2))],
        )
        .unwrap();
    patch_ws
        .set_resources(
            &game_now,
            "edit",
            stream(&game_now, PROPS),
            &[edit(0, vec![6u8; 900])],
        )
        .unwrap();
    patch_ws
        .add_resources(
            &game_now,
            "add",
            &[added(PROPS, b"lh2", 0xCC, &strings(["On", "Top"]))],
        )
        .unwrap();
    let suggested = suggested_dependencies(&game_now, &patch_ws, None, "patch").unwrap();
    assert_eq!(
        suggested.depends,
        BTreeMap::from([("base".to_owned(), ">=1.1.0".to_owned())])
    );
    // The mesh was edited as the base mod left it (the workspace keeps the
    // game's original): the mod records the base's data as its original.
    let mesh_key = key(&game, LEVEL, MESH);
    assert_eq!(
        suggested.made_on[&mesh_key],
        MadeOn {
            blob: Blob::of(&mesh(1)),
            mods: vec!["base".to_owned()],
            data: None,
        }
    );
    assert_eq!(
        patch_ws.change(&mesh_key).unwrap().original,
        Blob::of(&[7u8; 300])
    );
    let mut patch_info = v3_info("patch", "0.1-beta", Relations::default());
    let added_deps =
        add_suggested_dependencies(&mut patch_info, &game_now, &patch_ws, None).unwrap();
    assert_eq!(added_deps, ["base"]);
    let patch_path = temp.path().join("patch.zip");
    build_from_workspace(&patch_ws, &patch_info, None, None, &patch_path).unwrap();
    let manifest = ModArchive::open(&patch_path).unwrap().manifest().clone();
    assert_eq!(manifest.format_version, 3);
    assert_eq!(manifest.depends["base"], ">=1.1.0");

    // Installed while the base is in the game: it fits on top of it.
    let report = mods.install_file(&game_now, &patch_path, true).unwrap();
    assert!(report.issues.is_empty(), "{:?}", report.issues);
    assert_eq!(ids(&mods), ["base", "patch"]);
    // The patch wins its resources on purpose: no conflict to warn about.
    let conflicts = mods.conflicts(&game_now, true).unwrap();
    assert_eq!(conflicts.len(), 2, "{conflicts:?}");
    assert!(conflicts.iter().all(|c| c.patch && c.winner() == "patch"));
    assert!(
        mods.clashes(true).iter().all(|c| !c.is_fatal()),
        "{:?}",
        mods.clashes(true)
    );
    mods.apply(&game_now, ModApplyOptions::default()).unwrap();
    let game_now = GameInstance::open(root).unwrap();
    assert_eq!(game_data(&game_now, LEVEL, MESH), mesh(2));
    let props = game_now.open_stream(stream(&game_now, PROPS)).unwrap();
    assert_eq!(props.layout().resources.len(), 2);
    assert_eq!(props.resource_data(0).unwrap(), vec![6u8; 900]);
    assert_eq!(props.layout().resources[1].header.ids, [0xCC; 4]);
    drop(props);
    assert!(mods.check(&game_now).unwrap().is_empty());
    assert!(
        mods.status(&game_now)
            .unwrap()
            .streams
            .iter()
            .all(|s| s.up_to_date)
    );

    // The base cannot go below the patch; switched off, the patch does
    // not fit at all, even ignoring compatibility.
    let error = mods.move_mod("base", 1).unwrap_err().to_string();
    assert!(error.contains("`patch` needs `base`"), "{error}");
    assert_eq!(mods.dependents("base"), ["patch"]);
    mods.set_enabled("base", false).unwrap();
    let issues = mods.check(&game_now).unwrap();
    assert!(
        problems_of(&issues, "patch").iter().any(|p| matches!(
            p,
            Problem::DependencyDisabled { id, .. } if id == "base"
        )),
        "{issues:?}"
    );
    let ignore = ModApplyOptions {
        ignore_compatibility: true,
        ..ModApplyOptions::default()
    };
    let error = mods.apply(&game_now, ignore).unwrap_err().to_string();
    assert!(error.contains("needs mod `base`"), "{error}");
    assert_eq!(mods.disabled_dependencies("patch"), ["base"]);
    assert_eq!(mods.enable_with_dependencies("patch").unwrap(), ["base"]);
    assert!(mods.check(&game_now).unwrap().is_empty());

    // The patch alone off: the game is as with the base only.
    mods.set_enabled("patch", false).unwrap();
    mods.apply(&game_now, ModApplyOptions::default()).unwrap();
    assert_eq!(snapshot(root), with_base);
    mods.set_enabled("patch", true).unwrap();
    let game_now = GameInstance::open(root).unwrap();
    mods.apply(&game_now, ModApplyOptions::default()).unwrap();
    // Restoring the originals, and taking both out, give the game back.
    mods.unapply(&game_now, false).unwrap();
    assert_eq!(snapshot(root), pristine);
    let game_now = GameInstance::open(root).unwrap();
    mods.apply(&game_now, ModApplyOptions::default()).unwrap();
    assert_ne!(snapshot(root), pristine);
    mods.uninstall("patch").unwrap();
    mods.uninstall("base").unwrap();
    let game_now = GameInstance::open(root).unwrap();
    mods.apply(&game_now, ModApplyOptions::default()).unwrap();
    assert_eq!(snapshot(root), pristine);
    assert!(!mods.has_written());
}

#[test]
fn dependencies_versions_and_recommendations_are_checked() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let base = build_v3(
        &game,
        temp.path(),
        &v3_info("base", "1.0", Relations::default()),
        vec![(MESH, mesh(1))],
    );
    let needs_new = build_v3(
        &game,
        temp.path(),
        &v3_info("needs-new", "1.0", depends(&[("base", ">=2")])),
        vec![(STRINGS, strings(["N", "n"]))],
    );
    let needs_missing = build_v3(
        &game,
        &temp.path().join("m"),
        &v3_info("needs-missing", "1.0", depends(&[("nowhere", "*")])),
        vec![(STRINGS, strings(["M", "m"]))],
    );
    let mut mods = ModManager::open(&game).unwrap();
    // Installed before its dependency: the dependency goes above it.
    mods.install_file(&game, &needs_new, true).unwrap();
    mods.install_file(&game, &base, true).unwrap();
    assert_eq!(ids(&mods), ["base", "needs-new"]);

    // A wrong version stops applying unless compatibility is ignored.
    let issues = mods.check(&game).unwrap();
    let problems = problems_of(&issues, "needs-new");
    assert!(
        matches!(problems[..], [Problem::DependencyVersion { found, .. }] if found == "1.0"),
        "{problems:?}"
    );
    assert!(!problems[0].is_fatal());
    assert!(
        issues[0].describe().contains("version >=2"),
        "{}",
        issues[0].describe()
    );
    assert!(mods.apply(&game, ModApplyOptions::default()).is_err());
    let ignore = ModApplyOptions {
        ignore_compatibility: true,
        ..ModApplyOptions::default()
    };
    mods.apply(&game, ignore).unwrap();

    // A missing dependency cannot be ignored.
    let report = mods.install_file(&game, &needs_missing, true).unwrap();
    assert!(
        matches!(&report.issues[..], [i] if matches!(&i.problem, Problem::DependencyMissing { id, .. } if id == "nowhere")),
        "{:?}",
        report.issues
    );
    assert!(report.issues[0].is_fatal());
    assert!(mods.apply(&game, ignore).is_err());
    mods.uninstall("needs-missing").unwrap();

    // Recommendations are only a hint; the relations list tells them all.
    let mut rec = Relations::default();
    rec.recommends.insert("base".into(), ">=1".into());
    rec.recommends.insert("shiny".into(), "*".into());
    rec.load_after.push("needs-new".into());
    let hinted = build_v3(
        &game,
        &temp.path().join("h"),
        &v3_info("hinted", "2.0", rec),
        vec![(TEX_DATA, vec![1u8; 64])],
    );
    mods.install_file(&game, &hinted, true).unwrap();
    let issues = mods.check(&game).unwrap();
    let hints = problems_of(&issues, "hinted");
    assert!(
        matches!(hints[..], [Problem::Recommended { id, .. }] if id == "shiny"),
        "{hints:?}"
    );
    assert!(hints[0].is_notice());
    let relations = mods.relations("hinted");
    let state = |kind, id: &str| {
        relations
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .map(|r| r.state.clone())
    };
    use manager::{RelationKind, RelationState};
    assert_eq!(
        state(RelationKind::Recommends, "base"),
        Some(RelationState::Fine)
    );
    assert_eq!(
        state(RelationKind::Recommends, "shiny"),
        Some(RelationState::Missing)
    );
    assert_eq!(
        state(RelationKind::LoadAfter, "needs-new"),
        Some(RelationState::Fine)
    );
    let base_relations = mods.relations("base");
    assert!(
        base_relations
            .iter()
            .any(|r| r.kind == RelationKind::NeededBy && r.id == "needs-new"),
        "{base_relations:?}"
    );
    mods.apply(&game, ignore).unwrap();
}

#[test]
fn editions_the_mod_manager_and_incompatible_mods_are_checked() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let tested = Relations {
        editions: vec!["1.0.789.0".into()],
        ..Relations::default()
    };
    let path = build_v3(
        &game,
        temp.path(),
        &v3_info("tested", "1.0", tested),
        vec![(MESH, mesh(1))],
    );
    let mut mods = ModManager::open(&game).unwrap();
    let report = mods.install_file(&game, &path, true).unwrap();
    // The fake game is of no known edition: the mod does not fit, unless
    // compatibility is ignored.
    assert!(
        matches!(&report.issues[..], [i] if matches!(&i.problem, Problem::Edition { game: None, tested } if tested == &["1.0.789.0"])),
        "{:?}",
        report.issues
    );
    assert!(!report.issues[0].is_fatal());
    let error = mods
        .apply(&game, ModApplyOptions::default())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("tested on the editions 1.0.789.0"),
        "{error}"
    );
    let ignore = ModApplyOptions {
        ignore_compatibility: true,
        ..ModApplyOptions::default()
    };
    mods.apply(&game, ignore).unwrap();
    mods.uninstall("tested").unwrap();

    // A newer mod manager needed: cannot be ignored.
    let newer = Relations {
        requires_manager: Some(">=99".into()),
        ..Relations::default()
    };
    let path = build_v3(
        &game,
        &temp.path().join("n"),
        &v3_info("newer", "1.0", newer),
        vec![(MESH, mesh(2))],
    );
    let report = mods.install_file(&game, &path, true).unwrap();
    assert!(
        matches!(&report.issues[..], [i] if matches!(i.problem, Problem::ManagerTooOld { .. })),
        "{:?}",
        report.issues
    );
    assert!(
        report.issues[0]
            .describe()
            .contains("update Open Mod Manager")
    );
    assert!(mods.apply(&game, ignore).is_err());
    mods.uninstall("newer").unwrap();

    // Incompatible mods: a clash while both are enabled and the version matches.
    let mut against = Relations::default();
    against.incompatible.insert(
        "rival".into(),
        Incompatible {
            versions: ">=2".into(),
            reason: "both repaint the mesh".into(),
        },
    );
    let picky = build_v3(
        &game,
        &temp.path().join("p"),
        &v3_info("picky", "1.0", against),
        vec![(MESH, mesh(3))],
    );
    let rival_1 = build_v3(
        &game,
        &temp.path().join("r1"),
        &v3_info("rival", "1.5", Relations::default()),
        vec![(STRINGS, strings(["R", "r"]))],
    );
    let rival_2 = build_v3(
        &game,
        &temp.path().join("r2"),
        &v3_info("rival", "2.0", Relations::default()),
        vec![(STRINGS, strings(["R", "2"]))],
    );
    mods.install_file(&game, &picky, true).unwrap();
    mods.install_file(&game, &rival_1, true).unwrap();
    assert!(mods.clashes(true).is_empty());
    mods.install_file(&game, &rival_2, true).unwrap();
    let clashes = mods.clashes(true);
    assert!(
        matches!(&clashes[..], [c @ Clash::Incompatible { declared_by, other, .. }] if declared_by == "picky" && other == "rival" && c.is_fatal()),
        "{clashes:?}"
    );
    assert!(clashes[0].describe().contains("both repaint the mesh"));
    let error = mods.apply(&game, ignore).unwrap_err().to_string();
    assert!(error.contains("does not work with rival"), "{error}");
    mods.set_enabled("rival", false).unwrap();
    assert!(mods.clashes(true).is_empty());
    assert_eq!(mods.clashes(false).len(), 1);
    mods.apply(&game, ModApplyOptions::default()).unwrap();
}

#[test]
fn the_load_order_follows_the_rules() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let plain = |id: &str| v3_info(id, "1.0", Relations::default());
    let mut paths = Vec::new();
    for (i, id) in ["a", "b", "c"].into_iter().enumerate() {
        paths.push(build_v3(
            &game,
            &temp.path().join(id),
            &plain(id),
            vec![(MESH, mesh(i as u8 + 1))],
        ));
    }
    let mut mods = ModManager::open(&game).unwrap();
    for path in &paths {
        mods.install_file(&game, path, true).unwrap();
    }
    assert_eq!(ids(&mods), ["a", "b", "c"]);
    // `d` wants to be after `c` and before `a`. Installed last, it stays
    // there (the nearest place keeping both does not exist); sorting
    // finds the order that keeps both.
    let mut soft = Relations::default();
    soft.load_after.push("c".into());
    soft.load_before.push("a".into());
    let d = build_v3(
        &game,
        &temp.path().join("d"),
        &v3_info("d", "1", soft),
        vec![(STRINGS, strings(["D", "d"]))],
    );
    mods.install_file(&game, &d, true).unwrap();
    assert_eq!(ids(&mods), ["a", "b", "c", "d"]);
    assert_eq!(mods.rules().len(), 2);
    let report = mods.sort(true).unwrap();
    assert!(report.changed && report.dropped.is_empty(), "{report:?}");
    assert_eq!(report.order, ["b", "c", "d", "a"]);
    assert_eq!(
        ids(&mods),
        ["a", "b", "c", "d"],
        "a dry run changes nothing"
    );
    mods.sort(false).unwrap();
    assert_eq!(ids(&mods), ["b", "c", "d", "a"]);
    assert!(
        !mods.sort(true).unwrap().changed,
        "sorting twice moves nothing"
    );
    // The order survives reopening.
    let mut mods = ModManager::open(&game).unwrap();
    assert_eq!(ids(&mods), ["b", "c", "d", "a"]);
    // Moving `d` first breaks a soft rule: done, with a warning.
    let warnings = mods.move_mod("d", 0).unwrap();
    assert_eq!(ids(&mods), ["d", "b", "c", "a"]);
    assert!(
        warnings.len() == 1 && warnings[0].contains("`d` asks to be loaded after `c`"),
        "{warnings:?}"
    );
    mods.sort(false).unwrap();
    assert_eq!(ids(&mods), ["b", "c", "d", "a"]);

    // `e` needs `b`: enabled, it goes after `b` if it is not there yet.
    let e = build_v3(
        &game,
        &temp.path().join("e"),
        &v3_info("e", "1", depends(&[("b", "*")])),
        vec![(STRINGS, strings(["E", "e"]))],
    );
    mods.install_file(&game, &e, false).unwrap();
    let entry = |id: &str, enabled| manager::SetEntry {
        id: id.into(),
        enabled,
        choice: None,
    };
    mods.arrange(&[
        entry("e", false),
        entry("b", true),
        entry("c", true),
        entry("d", true),
        entry("a", true),
    ])
    .unwrap();
    assert_eq!(ids(&mods), ["e", "b", "c", "d", "a"]);
    mods.set_enabled("e", true).unwrap();
    assert_eq!(ids(&mods), ["b", "e", "c", "d", "a"]);
    let error = mods.move_mod("e", 0).unwrap_err().to_string();
    assert!(error.contains("`e` needs `b`"), "{error}");

    // A circle of dependencies cannot be sorted.
    let f = build_v3(
        &game,
        &temp.path().join("f"),
        &v3_info("f", "1", depends(&[("g", "*")])),
        vec![(TEX_DATA, vec![2u8; 64])],
    );
    let g = build_v3(
        &game,
        &temp.path().join("g"),
        &v3_info("g", "1", depends(&[("f", "*")])),
        vec![(TEX_DATA, vec![3u8; 64])],
    );
    mods.install_file(&game, &f, true).unwrap();
    mods.install_file(&game, &g, true).unwrap();
    let error = mods.sort(false).unwrap_err().to_string();
    assert!(
        error.contains("in a circle") && error.contains('f') && error.contains('g'),
        "{error}"
    );
    let issues = mods.check(&game).unwrap();
    assert!(
        issues
            .iter()
            .any(|i| matches!(i.problem, Problem::DependencyLater { .. })),
        "{issues:?}"
    );
}

/// `messages` of mod.json: the names a mod adds must be new to the game and
/// must not have the hash of a game message.
#[test]
fn messages_of_a_mod_must_not_be_messages_of_the_game() {
    let (_dir, game) = fake_game();
    let mut manifest = manifest_for(&game, &mesh(3));
    manifest.messages = vec!["evil_door_opened".into(), "Evil_Door_Closed".into()];
    manifest.validate().unwrap();
    // The field survives the JSON form and older readers may ignore it.
    let json = String::from_utf8(manifest.to_json().unwrap()).unwrap();
    assert!(json.contains("\"messages\""), "{json}");
    assert_eq!(
        ModManifest::parse(json.as_bytes()).unwrap().messages,
        manifest.messages
    );
    // A message of the game files and one named by the executable.
    for taken in ["boundary_fade_out", "iMsgPostSpawnInitialize"] {
        manifest.messages = vec![taken.into()];
        let error = manifest.validate().unwrap_err().to_string();
        assert!(error.contains("is a message of the game"), "{error}");
    }
    manifest.messages = vec![String::new()];
    assert!(manifest.validate().is_err());
    manifest.messages = Vec::new();
    assert!(
        !String::from_utf8(manifest.to_json().unwrap())
            .unwrap()
            .contains("messages")
    );
}

/// A voice line in a mod: the changed resources and the new file of the
/// archives travel together; the mod manager writes the file into its
/// overlay archive and takes it away again.
#[test]
fn mods_carry_new_files_of_the_archives() {
    use crate::container::big::BigArchive;
    use crate::workspace::tests::fake_game_with_files;
    use crate::workspace::{FileKey, ResourceEdit, StorageChoice, files};
    let (dir, game) = fake_game_with_files();
    let root = dir.path();
    let pristine = snapshot(root);
    let original_mesh = game_data(&game, LEVEL, MESH);
    let temp = tempfile::tempdir().unwrap();

    let mut ws = Workspace::create(temp.path().join("ws"), &game).unwrap();
    let new_key = FileKey::archive_entry("audiostreams\\c1_xxx_0\\d_doc1_xxx_0000001.exa.snu");
    let edits = vec![(
        stream(&game, LEVEL),
        vec![ResourceEdit {
            index: MESH,
            data: mesh(5),
            storage: StorageChoice::Keep,
        }],
    )];
    ws.change_resources_and_new_files(
        &game,
        "New voice line",
        &edits,
        vec![(new_key.clone(), vec![7; 4000])],
    )
    .unwrap();
    // An entry the game has cannot be added as new, and a file that is not
    // an archive entry cannot be added at all.
    let taken = FileKey::archive_entry("audiostreams\\a\\one.exa.snu");
    assert!(
        ws.change_resources_and_new_files(&game, "again", &[], vec![(taken, vec![1])])
            .is_err()
    );
    let loose = FileKey::loose("movies/common/new.vp6");
    assert!(
        ws.change_resources_and_new_files(&game, "loose", &[], vec![(loose, vec![1])])
            .is_err()
    );
    assert_eq!(ws.current_file(&game, &new_key).unwrap(), vec![7; 4000]);
    // One operation: undoing it takes the file and the resource back.
    ws.undo().unwrap();
    assert!(ws.file_change(&new_key).is_none() && ws.is_empty());
    ws.redo().unwrap();

    let out = temp.path().join("voice.zip");
    let report = build_from_workspace(&ws, &info("voice"), None, None, &out).unwrap();
    assert_eq!(report.format_version, FILES_VERSION);
    let mut package = ModArchive::open(&out).unwrap();
    let manifest = package.manifest().clone();
    assert_eq!(manifest.files.len(), 1);
    assert_eq!(manifest.files[0].key, new_key);
    assert!(package.warnings().is_empty(), "{:?}", package.warnings());
    package.verify().unwrap();
    // The selected resource takes the file of its operation along.
    let mesh_key = key(&game, LEVEL, MESH);
    let picked = manifest_from_workspace(&ws, &info("voice"), Some(&[mesh_key])).unwrap();
    assert_eq!(picked.files.len(), 1);
    // A version 3 manifest cannot carry files; bad names are refused.
    let mut stamped = manifest.clone();
    stamped.format_version = RELATIONS_VERSION;
    let error = stamped.validate().unwrap_err().to_string();
    assert!(error.contains("version 4 is needed"), "{error}");
    for bad in [
        "audiostreams\\..\\x.snu",
        "_doctor_toolkit\\overlay.txt",
        "a\\\\b",
        "Audiostreams\\x.snu",
    ] {
        let mut m = manifest.clone();
        m.files[0].key = FileKey::Archive(bad.to_owned());
        assert!(m.validate().is_err(), "{bad}");
    }
    let mut m = manifest.clone();
    m.files[0].key = FileKey::loose("movies/x.vp6");
    assert!(m.validate().is_err());

    let mut mods = ModManager::open(&game).unwrap();
    mods.install_file(&game, &out, true).unwrap();
    assert_eq!(
        snapshot(root),
        pristine,
        "installing does not touch the game"
    );
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(mods.has_written());
    let overlay = BigArchive::open(root.join("GODFATH0.viv")).unwrap();
    assert_eq!(overlay.entries[0].name, files::OVERLAY_MARKER);
    let entry = overlay
        .entries
        .iter()
        .find(|e| e.name == new_key.name())
        .unwrap();
    assert_eq!(overlay.read(entry).unwrap(), vec![7; 4000]);
    assert_eq!(
        fs::read(root.join("GODFATH1.viv")).unwrap(),
        pristine["GODFATH0.viv"],
        "the game's archives are renamed, not rewritten"
    );
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(5));
    // Applying again writes nothing; the workspace may not write meanwhile.
    let again = mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(again.written.is_empty(), "{:?}", again.written);
    assert!(ensure_mods_not_in_game(&game).is_err());

    // A disabled mod takes its file out of the game.
    mods.set_enabled("voice", false).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(!root.join("GODFATH2.viv").exists());
    assert_eq!(
        fs::read(root.join("GODFATH0.viv")).unwrap(),
        pristine["GODFATH0.viv"]
    );
    assert!(!mods.has_written());
    mods.set_enabled("voice", true).unwrap();
    mods.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(root.join("GODFATH2.viv").is_file());
    mods.unapply(&game, false).unwrap();
    assert!(!root.join("GODFATH2.viv").exists());
    assert_eq!(
        fs::read(root.join("GODFATH0.viv")).unwrap(),
        pristine["GODFATH0.viv"]
    );
    assert_eq!(game_data(&game, LEVEL, MESH), original_mesh);
}

/// A child stream that loads with its parent needs format version 4: an
/// older manager does not know `auto_load` and would install it disabled.
#[test]
fn a_child_stream_that_loads_with_its_parent_needs_format_4() {
    let (_dir, game) = fake_game();
    let mut manifest = manifest_for(&game, &mesh(3));
    let mut stream = new_stream_def(PROPS, 0x0777_0000, true);
    manifest.streams = vec![stream.clone()];
    assert_eq!(manifest.required_version(), ADDING_VERSION);
    stream.auto_load = true;
    manifest.streams = vec![stream];
    assert_eq!(manifest.required_version(), FILES_VERSION);
    manifest.format_version = RELATIONS_VERSION;
    let error = manifest.validate().unwrap_err().to_string();
    assert!(error.contains("version 4 is needed"), "{error}");
}

// ---------------------------------------------------------------- the lock

/// Stage 107: two programs keep the mods of one game in memory (Open Mod
/// Manager and the editor). A change by one is not lost when the other
/// changes the mods afterwards with the list it read earlier: the other
/// reads the mods again first. While one makes a change, the other is
/// refused with the holder named and changes nothing.
#[test]
fn two_programs_change_the_mods_without_losing_each_others_changes() {
    let (dir, game) = fake_game();
    let root = dir.path();
    let temp = tempfile::tempdir().unwrap();
    let a = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    let b = build_mod(
        &game,
        temp.path(),
        "b",
        vec![(STRINGS, strings(["B", "b"]))],
    );
    let ids =
        |mods: &ModManager| -> Vec<String> { mods.mods().iter().map(|m| m.id.clone()).collect() };

    let mut window = ModManager::open(&game).unwrap();
    let mut editor = ModManager::open(&game).unwrap();
    window.install_file(&game, &a, true).unwrap();
    // The editor's manager was read before: its installation keeps `a`.
    assert!(ids(&editor).is_empty());
    editor.install_file(&game, &b, true).unwrap();
    assert_eq!(ids(&editor), ["a", "b"]);
    assert_eq!(ids(&ModManager::open(&game).unwrap()), ["a", "b"]);

    // The window sees it when it looks again, and at its next change.
    assert_eq!(ids(&window), ["a"]);
    assert!(window.reload_if_changed().unwrap());
    assert!(!window.reload_if_changed().unwrap());
    assert_eq!(ids(&window), ["a", "b"]);
    editor.set_enabled("a", false).unwrap();
    window.move_mod("b", 0).unwrap();
    assert_eq!(ids(&window), ["b", "a"]);
    assert!(
        !window.get("a").unwrap().enabled,
        "the editor's change is kept"
    );

    // What one wrote into the game the other knows before it writes.
    window.apply(&game, ModApplyOptions::default()).unwrap();
    assert!(!editor.has_written());
    editor.set_enabled("a", true).unwrap();
    assert!(editor.has_written());
    let report = editor.apply(&game, ModApplyOptions::default()).unwrap();
    assert_eq!(
        report.streams,
        [(LEVEL.to_owned(), StreamAction::Rebuilt(2))]
    );
    assert_eq!(game_data(&game, LEVEL, MESH), mesh(1));
    assert_eq!(game_data(&game, LEVEL, STRINGS), strings(["B", "b"]));
    assert!(window.unapply(&game, false).is_ok());
    assert!(editor.reload_if_changed().unwrap() && !editor.has_written());

    // While another program holds the lock nothing is changed here.
    let before = snapshot(root);
    let registry = fs::read(mods_dir(root).join("registry.json")).unwrap();
    let held = RegistryLock::acquire(&mods_dir(root), "open-mod-manager").unwrap();
    let busy = |result: Result<()>| {
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains("are being changed by open-mod-manager (process"),
            "{error}"
        );
    };
    busy(editor.set_enabled("a", false));
    busy(editor.uninstall("b"));
    busy(editor.install_file(&game, &a, true).map(drop));
    busy(editor.apply(&game, ModApplyOptions::default()).map(drop));
    busy(editor.move_mod("a", 0).map(drop));
    busy(editor.save_set("mine"));
    // Looking is not a change.
    assert!(editor.sort(true).is_ok());
    assert_eq!(snapshot(root), before);
    assert_eq!(
        fs::read(mods_dir(root).join("registry.json")).unwrap(),
        registry
    );
    assert!(editor.get("a").unwrap().enabled);
    drop(held);
    editor.set_enabled("a", false).unwrap();
    assert!(editor.sets().unwrap().is_empty());
    editor.save_set("mine").unwrap();
    assert_eq!(RegistryLock::holder(&mods_dir(root)), None);

    // A game without mods gets no folder from a change that fails.
    let (other_dir, other) = fake_game();
    let mut none = ModManager::open(&other).unwrap();
    assert!(none.set_enabled("a", true).is_err());
    assert!(!other_dir.path().join("_doctor_toolkit").exists());
}

// ------------------------------------------- failures in the middle of a change

/// R01: what is in the place of a new mod and is not in the registry is
/// nobody's to delete.
#[test]
fn a_folder_the_registry_does_not_know_is_never_touched() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let theirs = mods.dir().join("a");
    fs::create_dir_all(&theirs).unwrap();
    fs::write(theirs.join("notes.txt"), "mine").unwrap();
    let path = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    let error = mods
        .install_file(&game, &path, true)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("left alone") && error.contains("install the mod again"),
        "{error}"
    );
    assert_eq!(fs::read(theirs.join("notes.txt")).unwrap(), b"mine");
    assert!(mods.mods().is_empty());
    assert_eq!(hidden(&mods), Vec::<String>::new());
    // Out of the way, the mod installs.
    fs::rename(&theirs, temp.path().join("moved")).unwrap();
    mods.install_file(&game, &path, true).unwrap();
    assert!(mods.get("a").unwrap().problem.is_none());
}

/// The names in the mod manager's folder that start with a dot.
fn hidden(mods: &ModManager) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(mods.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with('.'))
        .collect();
    names.sort();
    names
}

/// R01, R07: the version an update replaces is there until the registry is
/// written, and comes back when that fails.
#[test]
fn a_failed_update_keeps_the_version_before() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let one = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    mods.install_file(&game, &one, true).unwrap();
    let before = mods.get("a").unwrap().manifest.clone();
    // The registry cannot be written.
    let blocker = crate::atomic::refuse_writes(&mods.dir().join("registry.json"));
    let other = tempfile::tempdir().unwrap();
    let two = build_mod(&game, other.path(), "a", vec![(MESH, mesh(2))]);
    assert!(mods.install_file(&game, &two, true).is_err());
    let fresh = build_mod(&game, other.path(), "b", vec![(MESH, mesh(3))]);
    assert!(mods.install_file(&game, &fresh, true).is_err());
    assert!(!mods.dir().join("b").exists());
    // Neither does a change in memory outlive its failure.
    assert!(mods.set_enabled("a", false).is_err());
    assert!(mods.uninstall("a").is_err());
    let removed = mods.remove_undoable("a");
    assert!(removed.is_err());
    drop(blocker);
    for mods in [&mods, &ModManager::open(&game).unwrap()] {
        assert_eq!(order(mods), pairs(&[("a", true)]));
        let a = mods.get("a").unwrap();
        assert!(a.problem.is_none(), "{:?}", a.problem);
        assert_eq!(a.manifest, before);
        assert_eq!(hidden(mods), Vec::<String>::new());
    }
    mods.install_file(&game, &two, true).unwrap();
    assert_ne!(mods.get("a").unwrap().manifest, before);
}

/// A02-10: a program that stops between the two renames of an update leaves
/// the only copy of the mod aside.
#[test]
fn an_interrupted_update_gives_the_mod_back() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let path = build_mod(&game, temp.path(), "my-mod", vec![(MESH, mesh(1))]);
    mods.install_file(&game, &path, true).unwrap();
    let other = build_mod(&game, temp.path(), "b", vec![(MESH, mesh(2))]);
    let dir = mods.dir().to_path_buf();
    fs::rename(dir.join("my-mod"), dir.join(".old-my-mod-4242")).unwrap();
    fs::create_dir(dir.join(".staging-4242")).unwrap();
    // A manager open since before finds it with its next change…
    mods.install_file(&game, &other, true).unwrap();
    assert!(mods.get("my-mod").unwrap().problem.is_none());
    assert_eq!(hidden(&mods), Vec::<String>::new());
    // …a new one at once.
    fs::rename(dir.join("my-mod"), dir.join(".old-my-mod-4242")).unwrap();
    let view = ModManager::open_read_only(&game).unwrap();
    assert!(view.get("my-mod").unwrap().problem.is_some());
    assert!(dir.join(".old-my-mod-4242").is_dir());
    assert!(!dir.join("my-mod").exists());
    let mut mods = ModManager::open(&game).unwrap();
    assert!(mods.get("my-mod").unwrap().problem.is_none());
    // Stopped after the registry: the old version is the leftover.
    fs::create_dir(dir.join(".old-my-mod-4242")).unwrap();
    // Not of an installed mod: only put back, never deleted.
    fs::create_dir(dir.join(".old-gone-7")).unwrap();
    fs::write(dir.join(".old-gone-7/file"), "x").unwrap();
    mods.set_enabled("b", false).unwrap();
    assert_eq!(hidden(&mods), Vec::<String>::new());
    assert!(dir.join("gone/file").is_file());
}

/// R02: what one window can still bring back is not a leftover for another.
#[test]
fn files_kept_for_an_undo_outlive_another_manager() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    for id in ["a", "b"] {
        let path = build_mod(&game, temp.path(), id, vec![(MESH, mesh(1))]);
        mods.install_file(&game, &path, true).unwrap();
    }
    let removed = mods.remove_undoable("a").unwrap();
    let mut other = ModManager::open(&game).unwrap();
    assert_eq!(other.purge_removed().unwrap(), 0);
    // An installation cleans up too, and leaves them as well.
    let path = build_mod(&game, temp.path(), "c", vec![(MESH, mesh(1))]);
    other.install_file(&game, &path, true).unwrap();
    mods.restore_removed(&removed).unwrap();
    assert!(mods.get("a").unwrap().problem.is_none());
    assert_eq!(hidden(&mods), Vec::<String>::new());
    // The undo is given up (or its program was killed): a leftover.
    drop(removed);
    drop(mods.remove_undoable("a").unwrap());
    assert_eq!(hidden(&mods).len(), 2);
    assert_eq!(other.purge_removed().unwrap(), 1);
    assert_eq!(hidden(&mods), Vec::<String>::new());
    // Left by a version without the marks: kept for a day.
    let nanos = |ago: u64| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        (now - std::time::Duration::from_secs(ago)).as_nanos()
    };
    let young = mods.dir().join(format!(".removed-x-y-1-{}", nanos(60)));
    let old = mods.dir().join(format!(".removed-x-y-1-{}", nanos(90_000)));
    fs::create_dir(&young).unwrap();
    fs::create_dir(&old).unwrap();
    assert_eq!(mods.purge_removed().unwrap(), 1);
    assert!(young.is_dir() && !old.exists());
}

/// R12: an undo that could not be made can be made later.
#[test]
fn a_failed_undo_of_a_removal_can_be_repeated() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let path = build_mod(&game, temp.path(), "a", vec![(MESH, mesh(1))]);
    mods.install_file(&game, &path, true).unwrap();
    let removed = mods.remove_undoable("a").unwrap();
    let blocker = crate::atomic::refuse_writes(&mods.dir().join("registry.json"));
    assert!(mods.restore_removed(&removed).is_err());
    assert!(mods.get("a").is_none());
    drop(blocker);
    mods.restore_removed(&removed).unwrap();
    assert!(mods.get("a").unwrap().problem.is_none());
}

/// R06: a mod could be called as the lock file. Its folder then stood in
/// the place of the lock, and nothing could be changed any more.
#[test]
fn a_mod_called_as_the_lock_file_does_not_block_the_others() {
    assert_eq!(id_from_name("Lock"), "lock-mod");
    validate_id_form("lock").unwrap();
    let error = validate_id("lock").unwrap_err().to_string();
    assert!(error.contains("lock-mod"), "{error}");
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    for id in ["a", "b"] {
        let path = build_mod(&game, temp.path(), id, vec![(MESH, mesh(1))]);
        mods.install_file(&game, &path, true).unwrap();
    }
    // As 1.4.1 left it.
    let dir = mods.dir().to_path_buf();
    fs::remove_file(dir.join("lock")).unwrap();
    fs::rename(dir.join("a"), dir.join("lock")).unwrap();
    for file in ["registry.json", "lock/mod.json"] {
        let text = fs::read_to_string(dir.join(file)).unwrap();
        fs::write(
            dir.join(file),
            text.replace("\"id\": \"a\"", "\"id\": \"lock\""),
        )
        .unwrap();
    }
    let mut mods = ModManager::open(&game).unwrap();
    let problem = mods.get("lock").unwrap().problem.clone().unwrap();
    assert!(problem.contains("cannot have the id `lock`"), "{problem}");
    mods.set_enabled("b", false).unwrap();
    assert!(dir.join("lock").is_file());
    assert!(mods.get("lock").unwrap().dir().join("mod.json").is_file());
    // It can be removed, brought back and uninstalled.
    let removed = mods.remove_undoable("lock").unwrap();
    mods.restore_removed(&removed).unwrap();
    assert!(mods.get("lock").unwrap().dir().join("mod.json").is_file());
    mods.uninstall("lock").unwrap();
    assert_eq!(order(&mods), pairs(&[("b", false)]));
    assert_eq!(hidden(&mods), Vec::<String>::new());
}

/// R08: an undo takes back its own change, not what others did since.
#[test]
fn an_undo_leaves_the_changes_of_others() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let mod_of = |id: &str| build_mod(&game, temp.path(), id, vec![(MESH, mesh(1))]);
    for id in ["a", "b", "c"] {
        mods.install_file(&game, &mod_of(id), true).unwrap();
    }
    let mut other = ModManager::open(&game).unwrap();
    // Installed elsewhere before the change this manager makes.
    other.install_file(&game, &mod_of("d"), true).unwrap();
    let (_, change) = mods.rearranging(|m| m.set_enabled("a", false)).unwrap();
    // …and after it: another mod, another switch, one of ours gone.
    other.install_file(&game, &mod_of("e"), true).unwrap();
    other.set_enabled("b", false).unwrap();
    other.uninstall("c").unwrap();
    assert!(mods.undo_arrangement(&change).unwrap());
    let now = [("a", true), ("b", false), ("d", true), ("e", true)];
    assert_eq!(order(&mods), pairs(&now));

    // A move goes back among the mods it knew; a new one keeps its place.
    let (_, change) = mods.rearranging(|m| m.move_mod("a", 3)).unwrap();
    assert_eq!(ids(&mods), ["b", "d", "e", "a"]);
    other.install_file(&game, &mod_of("f"), true).unwrap();
    other.move_mod("f", 0).unwrap();
    assert!(mods.undo_arrangement(&change).unwrap());
    assert_eq!(ids(&mods), ["f", "a", "b", "d", "e"]);

    // Somebody else ordered them since: that order stays, and it is said.
    let (_, change) = mods.rearranging(|m| m.move_mod("e", 0)).unwrap();
    other.move_mod("d", 1).unwrap();
    let theirs: Vec<String> = ids(&other).iter().map(|s| (*s).to_owned()).collect();
    assert!(!mods.undo_arrangement(&change).unwrap());
    assert_eq!(ids(&mods), theirs);
}

/// A02-08: two mods with one file of the archives.
#[test]
fn mods_with_the_same_file_of_the_archives_are_told() {
    let (dir, _) = fake_game();
    let archive = crate::container::big::build_archive(&[(
        "audiostreams\\a\\one.exa.snu".into(),
        vec![1; 50],
    )])
    .unwrap();
    fs::write(dir.path().join("GODFATH0.viv"), archive).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let file = FileKey::archive_entry("audiostreams\\new\\same.exa.snu");
    for (id, byte) in [("a", 1u8), ("b", 2), ("c", 2)] {
        let mut ws = Workspace::create(temp.path().join(format!("ws-{id}")), &game).unwrap();
        ws.change_resources_and_new_files(&game, "f", &[], vec![(file.clone(), vec![byte; 400])])
            .unwrap();
        let out = temp.path().join(format!("{id}.zip"));
        build_from_workspace(&ws, &info(id), None, None, &out).unwrap();
        mods.install_file(&game, &out, true).unwrap();
    }
    let clash = |same_data, ids: &[&str]| Clash::File {
        key: file.clone(),
        mods: ids.iter().map(|s| (*s).to_owned()).collect(),
        same_data,
    };
    let clashes = mods.clashes(true);
    assert_eq!(clashes, [clash(false, &["a", "b", "c"])]);
    assert!(!clashes[0].is_fatal());
    assert!(
        clashes[0].describe().contains("the file of c is used"),
        "{}",
        clashes[0].describe()
    );
    mods.set_enabled("a", false).unwrap();
    assert_eq!(mods.clashes(true), [clash(true, &["b", "c"])]);
    mods.set_enabled("b", false).unwrap();
    assert!(mods.clashes(true).is_empty());
    mods.apply(&game, ModApplyOptions::default()).unwrap();
}

/// A02-09: the names of old patches are in no named encoding, and an id has
/// Latin letters only.
#[test]
fn vpat_patches_with_russian_names_are_told_apart() {
    let (_dir, game) = fake_game();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let cp1251 = |text: &str| -> Vec<u8> {
        text.chars()
            .map(|c| match u32::from(c) {
                n @ 0x410..=0x44F => (n - 0x410 + 0xC0) as u8,
                n => n as u8,
            })
            .collect()
    };
    // `write_vpat` takes a name of ASCII: the bytes are put in its place.
    let patch = |file: &str, name: &[u8], byte: u8| {
        let path = temp.path().join(file);
        write_vpat(
            &path,
            "NAME",
            &[(
                "gf2\\level.str",
                vec![vpat_resource(&game, MESH, mesh(byte))],
            )],
        );
        let data = fs::read(&path).unwrap();
        let at = data.windows(5).position(|w| w == b"NAME\0").unwrap();
        fs::write(&path, [&data[..at], name, &data[at + 4..]].concat()).unwrap();
        path
    };
    let mut installed = Vec::new();
    for (file, name) in [
        ("a.vpat", cp1251("Оружие")),
        ("b.vpat", cp1251("Машины")),
        ("c.vpat", "Одежда".as_bytes().to_vec()),
        ("d.vpat", b"M\xFCller 2".to_vec()),
        ("e.vpat", b"Plain Name".to_vec()),
    ] {
        let report = mods
            .install_file(&game, &patch(file, &name, 1), true)
            .unwrap();
        assert_eq!(report.replaced_version, None, "{file}");
        validate_id(&report.id).unwrap();
        installed.push(report.name);
        if file == "e.vpat" {
            assert_eq!(report.id, "plain-name");
        }
    }
    assert_eq!(
        installed,
        ["Оружие", "Машины", "Одежда", "Müller 2", "Plain Name"]
    );
    // The same patch again updates itself.
    let again = mods
        .install_file(&game, &patch("a2.vpat", &cp1251("Оружие"), 2), true)
        .unwrap();
    assert!(again.replaced_version.is_some());
    assert_eq!(mods.mods().len(), 5);

    // …also the one installed by 1.4.1, as `mod` under the misread name.
    mods.uninstall(&again.id).unwrap();
    let path = build_mod(&game, temp.path(), "mod", vec![(MESH, mesh(1))]);
    mods.install_file(&game, &path, true).unwrap();
    let json = mods.dir().join("mod/mod.json");
    let mut manifest = mods.get("mod").unwrap().manifest.clone();
    manifest.name = cp1251("Оружие").iter().map(|&b| b as char).collect();
    manifest.converted_from = Some("vpat".into());
    fs::write(&json, manifest.to_json().unwrap()).unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let other = mods
        .install_file(&game, &patch("b2.vpat", &cp1251("Машины"), 2), true)
        .unwrap();
    assert_ne!(other.id, "mod");
    let report = mods
        .install_file(&game, &patch("a3.vpat", &cp1251("Оружие"), 2), true)
        .unwrap();
    assert_eq!(report.id, "mod");
    assert_eq!(mods.get("mod").unwrap().manifest.name, "Оружие");
}

/// A02-21: files and modules count towards the size of a mod too.
#[test]
fn the_size_of_a_mod_counts_everything_it_carries() {
    let (_dir, game) = fake_game();
    let mut manifest = manifest_for(&game, b"data");
    manifest.format_version = NATIVE_VERSION;
    let hash = |i: u64| Blob::of(&i.to_le_bytes()).sha256;
    manifest.files = (0..=MAX_TOTAL_SIZE / MAX_PAYLOAD_SIZE)
        .map(|i| ModFile {
            key: FileKey::archive_entry(&format!("audiostreams\\new\\{i}.exa.snu")),
            payload: Blob {
                sha256: hash(i),
                size: MAX_PAYLOAD_SIZE,
            },
            label: String::new(),
        })
        .collect();
    let error = manifest.validate().unwrap_err().to_string();
    assert!(error.contains("add up to"), "{error}");
}
