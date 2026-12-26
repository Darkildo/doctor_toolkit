//! Tests of the index, search and unpack/pack on a miniature game directory.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::container::ustream::{FileHeader, ResourceHeader, Storage, StreamWriter};
use crate::game::GameInstance;
use crate::hash::sdbm;
use crate::io::Endian;
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::Hash32;
use crate::resource::variabledictionary::{Variable, VariableDictionary};
use crate::workspace::Workspace;

use super::unpack::{self, FileKind, Manifest, PackOptions, UnpackOptions};
use super::{Dictionary, GameIndex, NameKind, Origin, Query, search};

fn stream_bytes(resources: &[(&[u8], u32, Vec<u8>)]) -> Vec<u8> {
    let mut writer = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (tag, id, data) in resources {
        let header = ResourceHeader {
            mem_policy: sdbm(b"default"),
            alignment: 0x10,
            type_id: sdbm(tag),
            ids: [*id; 4],
            data_size: 0,
        };
        writer.push_resource(&header, data, Storage::Raw).unwrap();
    }
    writer.finish()
}

fn strings() -> StringTable {
    StringTable {
        version: 1,
        flags: 0x4000,
        languages: vec![],
        hashes: vec![1, 2],
        strings: vec![vec!["Hello Don".into(), "Goodbye".into()]],
    }
}

fn variables() -> Vec<u8> {
    VariableDictionary {
        version: 4,
        variables: vec![Variable {
            name: "poi_active".into(),
            hash: Hash32(0xAAAA),
            kind: 1,
            value: 0,
            name_offset: 0,
        }],
    }
    .encode()
}

/// `gf2/a.str`: a string table, a variable dictionary and an effect;
/// `gf2/b.str`: another effect.
fn sample_game() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("gf2")).unwrap();
    let a = stream_bytes(&[
        (b"lh2", 0x10, strings().to_bytes().unwrap()),
        (b"variabledictionary", 0x20, variables()),
        (b"vfx", 0x30, b"fire_big\0\x01\x02ember1\0".to_vec()),
    ]);
    std::fs::write(dir.path().join("gf2/a.str"), a).unwrap();
    write_b(dir.path(), 0x31);
    dir
}

fn write_b(root: &Path, id: u32) {
    let b = stream_bytes(&[(b"vfx", id, b"smoke_puff\0".to_vec())]);
    // A new file (new inode), as `workspace apply` writes it.
    let path = root.join("gf2/b.str");
    let _ = std::fs::remove_file(&path);
    std::fs::write(path, b).unwrap();
}

fn find(index: &GameIndex, line: &str) -> Vec<String> {
    let query = Query::parse(line).unwrap();
    let (results, total) = search::search(index, &query, 0);
    assert_eq!(results.len(), total);
    results
        .iter()
        .map(|r| index.key(r.record).to_string())
        .collect()
}

#[test]
fn index_names_texts_and_search() {
    let dir = sample_game();
    let game = GameInstance::open(dir.path()).unwrap();
    let index = GameIndex::build(&game, &|_, _| {});
    assert_eq!(index.len(), 4);
    assert_eq!(index.record_errors(), 0);
    let fire = index
        .find_key(&"gf2/a:vfx:00000030".parse().unwrap())
        .unwrap();
    assert_eq!(index.record(fire).name(), Some("fire_big"));
    assert!(
        index
            .record(fire)
            .names
            .contains(&(NameKind::Text, "ember1".into()))
    );

    assert_eq!(find(&index, "ember"), ["gf2/a:vfx:00000030"]);
    assert_eq!(find(&index, "SMOKE"), ["gf2/b:vfx:00000031"]);
    assert_eq!(find(&index, "*_puff"), ["gf2/b:vfx:00000031"]);
    assert_eq!(
        find(&index, "type:vfx stream:gf2/a"),
        ["gf2/a:vfx:00000030"]
    );
    assert_eq!(find(&index, "text:goodbye"), ["gf2/a:lh2:00000010"]);
    assert_eq!(
        find(&index, "0x0000aaaa"),
        ["gf2/a:variabledictionary:00000020"]
    );
    assert_eq!(find(&index, "0x00000002"), ["gf2/a:lh2:00000010"]);
    assert_eq!(find(&index, "gf2/b:vfx:00000031"), ["gf2/b:vfx:00000031"]);
    assert!(find(&index, "nothing like this").is_empty());

    let dict = Dictionary::for_game(&index);
    assert_eq!(
        dict.lookup(0xAAAA),
        [("poi_active", Origin::Stored(sdbm(b"variabledictionary")))]
    );
    assert!(dict.knows(sdbm(b"smoke_puff")));
    let unknown = super::dictionary::unknown_hashes(&index, &dict);
    assert!(
        unknown
            .iter()
            .any(|u| u.kind == "string entry" && u.hash == 2)
    );
}

#[test]
fn dictionary_names_entries_by_texts_and_build_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("gf2/cuba")).unwrap();
    let entry = sdbm(b"menu_title");
    // A table whose texts are entry names, as `gf2/text/d70e6b6c`.
    let names = StringTable {
        version: 1,
        flags: 0x4000,
        languages: vec![],
        hashes: vec![entry, 7],
        strings: vec![vec!["MENU_Title".into(), "not a name".into()]],
    };
    let path_id = sdbm(b"levels\\gf2\\cuba\\streams\\cuba\\local.smb");
    let stream = stream_bytes(&[
        (b"lh2", 0x10, names.to_bytes().unwrap()),
        (b"smb", path_id, vec![0; 4]),
        (b"sbk", 0x1234, vec![0; 4]),
        (b"newtype", 0x40, vec![0; 4]),
    ]);
    std::fs::write(dir.path().join("gf2/cuba/local.str"), stream).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let index = GameIndex::build(&game, &|_, _| {});
    let dict = Dictionary::for_game(&index);
    assert_eq!(
        dict.lookup(entry),
        [("MENU_Title", Origin::Computed(super::HashFn::SdbmLower))]
    );
    assert!(dict.lookup(sdbm(b"not a name")).is_empty());
    assert_eq!(
        dict.lookup(path_id),
        [(
            "levels\\gf2\\cuba\\streams\\cuba\\local.smb",
            Origin::Computed(super::HashFn::Sdbm)
        )]
    );
    let unknown = super::dictionary::unknown_hashes(&index, &dict);
    let kinds: Vec<(&str, u32)> = unknown.iter().map(|u| (u.kind.as_str(), u.hash)).collect();
    assert!(kinds.contains(&("sbk id", 0x1234)), "{kinds:?}");
    assert!(kinds.contains(&("type tag", sdbm(b"newtype"))), "{kinds:?}");
    assert!(kinds.contains(&("string entry", 7)), "{kinds:?}");
    assert!(!kinds.iter().any(|k| k.1 == entry || k.1 == path_id));
}

#[test]
fn name_filters_are_private_to_each_database_overlay_and_refresh() {
    let source = sample_game();
    let dir = tempfile::tempdir().unwrap();
    let original = GameInstance::open(source.path()).unwrap();
    let db = crate::asset_db::Database::build(&original, &dir.path().join("db")).unwrap();
    let game = GameInstance::from_database(db);
    let base = GameIndex::build(&game, &|_, _| {});
    let mut ws = Workspace::for_project(&game, &dir.path().join("workspace")).unwrap();
    let b = game.find_stream("gf2/b").unwrap();
    let key = "gf2/b:vfx:00000031";
    assert_eq!(find(&base, "smoke"), [key]);
    assert!(find(&base, "spark").is_empty());
    ws.set_resource(&game, b, 0, b"new_spark\0".to_vec(), "rename")
        .unwrap();
    let mut edited = base.with_workspace(&game, &ws).unwrap();
    assert!(find(&edited, "smoke").is_empty());
    assert_eq!(find(&edited, "spark"), [key]);
    assert_eq!(find(&base, "smoke"), [key]);
    ws.undo().unwrap();
    let restored = base.with_workspace(&game, &ws).unwrap();
    assert_eq!(find(&restored, "smoke"), [key]);
    assert!(find(&restored, "spark").is_empty());
    assert_eq!(find(&edited, "spark"), [key]);
    edited.refresh(&game, None, &|_, _| {});
    assert!(find(&edited, "spark").is_empty());
    assert_eq!(find(&edited, "smoke"), [key]);
}

#[test]
fn cache_is_reused_and_refreshed_per_stream() {
    let dir = sample_game();
    let cache_dir = tempfile::tempdir().unwrap();
    let cache = cache_dir.path().join("index.bin");
    let game = GameInstance::open(dir.path()).unwrap();

    let (_, report) = GameIndex::open(&game, Some(&cache), &|_, _| {});
    assert_eq!((report.reused, report.rebuilt), (0, 2));
    assert_eq!(report.saved.as_deref(), Some(cache.as_path()));

    let (mut index, report) = GameIndex::open(&game, Some(&cache), &|_, _| {});
    assert_eq!((report.reused, report.rebuilt), (2, 0));
    assert!(report.saved.is_none());

    write_b(dir.path(), 0x32);
    let report = index.refresh(&game, Some(&cache), &|_, _| {});
    assert_eq!((report.reused, report.rebuilt), (1, 1));
    assert_eq!(find(&index, "smoke"), ["gf2/b:vfx:00000032"]);
    let (reopened, report) = GameIndex::open(&game, Some(&cache), &|_, _| {});
    assert_eq!((report.reused, report.rebuilt), (2, 0));
    assert_eq!(find(&reopened, "smoke"), ["gf2/b:vfx:00000032"]);

    // The same directory written in another way (A06-13).
    let name = dir.path().file_name().unwrap();
    let other_text = dir.path().join("gf2/../..").join(name);
    let same_game = GameInstance::open(&other_text).unwrap();
    let (_, report) = GameIndex::open(&same_game, Some(&cache), &|_, _| {});
    assert_eq!((report.reused, report.cache_error), (2, None));

    // A cache of another game directory is ignored, not trusted.
    let other = sample_game();
    let other_game = GameInstance::open(other.path()).unwrap();
    let (_, report) = GameIndex::open(&other_game, Some(&cache), &|_, _| {});
    assert!(report.cache_error.is_some());
    assert_eq!(report.rebuilt, 2);
}

#[test]
fn unpack_gives_the_edits_of_a_workspace() {
    let dir = sample_game();
    let game = GameInstance::open(dir.path()).unwrap();
    let index = GameIndex::build(&game, &|_, _| {});
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let selection = unpack::select(&game, &["gf2/a".to_owned()], &[]).unwrap();
    let stream = selection[0].0;
    let layout = game.open_stream(stream).unwrap().layout().clone();
    let find = |tag: &[u8]| {
        layout
            .resources
            .iter()
            .position(|r| r.header.type_id == sdbm(tag))
            .unwrap()
    };
    let (strings, vfx) = (find(b"lh2"), find(b"vfx"));
    let mut table = StringTable::parse(&ws.current_data(&game, stream, strings).unwrap()).unwrap();
    table.strings[0][1] = "Edited".into();
    ws.set_string_table(&game, stream, strings, &table).unwrap();
    ws.set_resource(&game, stream, vfx, b"fire_edit\0".to_vec(), "Edit")
        .unwrap();
    let export = |ws: Option<&Workspace>| {
        let out = tempfile::tempdir().unwrap();
        let options = UnpackOptions::default();
        let (progress, cancel) = (|_: usize, _: usize| {}, AtomicBool::new(false));
        unpack::unpack_edited(
            &game,
            ws,
            Some(&index),
            &selection,
            out.path(),
            options,
            &progress,
            &cancel,
        )
        .unwrap();
        let read = |name: &str| std::fs::read_to_string(out.path().join(name)).unwrap();
        let text = read("gf2/a/lh2/00000010.json") + &read("gf2/a/vfx/fire_big.bin");
        (out, text)
    };
    let (_, text) = export(None);
    assert!(text.contains("Goodbye") && text.contains("fire_big"));
    let (out, text) = export(Some(&ws));
    assert!(
        text.contains("Edited") && text.contains("fire_edit"),
        "{text}"
    );
    // A change made in the exported file goes over the edit, without a
    // warning that the game changed.
    let json = out.path().join("gf2/a/lh2/00000010.json");
    let text = std::fs::read_to_string(&json).unwrap();
    std::fs::write(&json, text.replace("Edited", "Again")).unwrap();
    let report = unpack::pack(&game, out.path(), &PackOptions::default()).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(report.changed.len(), 1);
    // Written into the game, and the change taken back since: not what the
    // file still holds.
    let mut ws = Workspace::open(ws.dir()).unwrap();
    ws.apply(&game, Default::default()).unwrap();
    while ws.undo().unwrap().is_some() {}
    let game = GameInstance::open(dir.path()).unwrap();
    let out = tempfile::tempdir().unwrap();
    unpack::unpack_edited(
        &game,
        Some(&ws),
        Some(&index),
        &selection,
        out.path(),
        UnpackOptions::default(),
        &|_, _| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    let text = std::fs::read_to_string(out.path().join("gf2/a/lh2/00000010.json")).unwrap();
    assert!(text.contains("Goodbye"), "{text}");
}

#[test]
fn unpack_and_pack_raw_and_strings() {
    let dir = sample_game();
    let game = GameInstance::open(dir.path()).unwrap();
    let index = GameIndex::build(&game, &|_, _| {});
    let out = tempfile::tempdir().unwrap();
    let selection = unpack::select(&game, &[], &[]).unwrap();
    let report = unpack::unpack(
        &game,
        Some(&index),
        &selection,
        out.path(),
        UnpackOptions::default(),
        &|_, _| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.resources, 4);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let manifest = Manifest::read(out.path()).unwrap();
    let paths: Vec<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "gf2/a/lh2/00000010.json",
            "gf2/a/variabledictionary/00000020.bin",
            "gf2/a/variabledictionary/00000020.json",
            "gf2/a/vfx/fire_big.bin",
            "gf2/b/vfx/smoke_puff.bin",
        ]
    );
    let options = PackOptions::default();
    assert!(
        unpack::pack(&game, out.path(), &options)
            .unwrap()
            .changed
            .is_empty()
    );

    std::fs::write(out.path().join("gf2/a/vfx/fire_big.bin"), b"fire_small\0").unwrap();
    let json = out.path().join("gf2/a/lh2/00000010.json");
    let text = std::fs::read_to_string(&json).unwrap();
    std::fs::write(&json, text.replace("Goodbye", "Farewell")).unwrap();
    let dry = PackOptions {
        dry_run: true,
        ..PackOptions::default()
    };
    assert_eq!(
        unpack::pack(&game, out.path(), &dry).unwrap().changed.len(),
        2
    );
    assert!(!Workspace::exists(&Workspace::default_dir(game.root())));

    let report = unpack::pack(&game, out.path(), &options).unwrap();
    assert!(report.changed.iter().all(|f| f.recorded));
    let ws = Workspace::open(report.workspace.unwrap()).unwrap();
    let keys: Vec<String> = ws.changes().map(|c| c.key.to_string()).collect();
    assert_eq!(keys, ["gf2/a:lh2:00000010", "gf2/a:vfx:00000030"]);
    let table = StringTable::parse(&ws.data(&keys[0].parse().unwrap()).unwrap().unwrap()).unwrap();
    assert_eq!(table.strings[0], ["Hello Don", "Farewell"]);

    // Editing the JSON of the variable dictionary is not supported.
    let view = out.path().join("gf2/a/variabledictionary/00000020.json");
    std::fs::write(&view, "{}").unwrap();
    let error = unpack::pack(&game, out.path(), &options).unwrap_err();
    assert!(error.to_string().contains("00000020.json"), "{error}");
    assert_eq!(manifest.files[2].kind, FileKind::View);
}

fn unpack_into(
    game: &GameInstance,
    selection: &unpack::Selection,
    out: &Path,
    overwrite: bool,
) -> crate::Result<unpack::UnpackReport> {
    let index = GameIndex::build(game, &|_, _| {});
    unpack::unpack(
        game,
        Some(&index),
        selection,
        out,
        UnpackOptions {
            overwrite,
            ..UnpackOptions::default()
        },
        &|_, _| {},
        &AtomicBool::new(false),
    )
}

/// A06-01: a second unpack wrote over what the author had changed.
#[test]
fn a_second_unpack_keeps_changed_files() {
    let dir = sample_game();
    let game = GameInstance::open(dir.path()).unwrap();
    let out = tempfile::tempdir().unwrap();
    let all = unpack::select(&game, &[], &[]).unwrap();
    unpack_into(&game, &all, out.path(), false).unwrap();
    let vfx = out.path().join("gf2/a/vfx/fire_big.bin");
    let original = std::fs::read(&vfx).unwrap();
    std::fs::write(&vfx, b"fire_small\0").unwrap();
    // A file nobody exported stands where one would go.
    let mut manifest = Manifest::read(out.path()).unwrap();
    manifest.files.retain(|f| !f.path.contains("smoke_puff"));
    let text = serde_json::to_string(&manifest).unwrap();
    std::fs::write(out.path().join(unpack::MANIFEST), text).unwrap();
    std::fs::write(out.path().join("gf2/b/vfx/smoke_puff.bin"), b"mine").unwrap();

    let report = unpack_into(&game, &all, out.path(), false).unwrap();
    assert_eq!(
        report.kept,
        ["gf2/a/vfx/fire_big.bin", "gf2/b/vfx/smoke_puff.bin"]
    );
    assert_eq!(report.files, 3);
    assert_eq!(std::fs::read(&vfx).unwrap(), b"fire_small\0");
    // The change is still one for `pack`.
    std::fs::remove_file(out.path().join("gf2/b/vfx/smoke_puff.bin")).unwrap();
    let (_, changed, _) = unpack::changed_files(out.path()).unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].path, "gf2/a/vfx/fire_big.bin");

    let report = unpack_into(&game, &all, out.path(), true).unwrap();
    assert!(report.kept.is_empty());
    assert_eq!(std::fs::read(&vfx).unwrap(), original);
    assert!(unpack::changed_files(out.path()).unwrap().1.is_empty());
}

/// A06-01: two resources of one name, exported one after the other, went to
/// one file.
#[test]
fn exports_one_after_the_other_do_not_share_a_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("gf2")).unwrap();
    let bytes = stream_bytes(&[
        (b"vfx", 0x30, b"same_name\0A".to_vec()),
        (b"vfx", 0x31, b"same_name\0B".to_vec()),
    ]);
    std::fs::write(dir.path().join("gf2/a.str"), bytes).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let out = tempfile::tempdir().unwrap();
    for r in [0, 1, 1, 0] {
        let report = unpack_into(&game, &vec![(0, vec![r])], out.path(), false).unwrap();
        assert!(report.kept.is_empty(), "{:?}", report.kept);
    }
    let manifest = Manifest::read(out.path()).unwrap();
    let files: Vec<(&str, Vec<u8>)> = manifest
        .files
        .iter()
        .map(|f| {
            (
                f.path.as_str(),
                std::fs::read(out.path().join(&f.path)).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            ("gf2/a/vfx/same_name.bin", b"same_name\0A".to_vec()),
            ("gf2/a/vfx/same_name_00000031.bin", b"same_name\0B".to_vec()),
        ]
    );
}

/// A06-18: a damaged manifest was replaced with an empty one, and with it
/// went what tells the changed files.
#[test]
fn a_damaged_manifest_stops_an_unpack() {
    let dir = sample_game();
    let game = GameInstance::open(dir.path()).unwrap();
    let out = tempfile::tempdir().unwrap();
    let all = unpack::select(&game, &[], &[]).unwrap();
    unpack_into(&game, &all, out.path(), false).unwrap();
    let vfx = out.path().join("gf2/a/vfx/fire_big.bin");
    std::fs::write(&vfx, b"mine").unwrap();
    let path = out.path().join(unpack::MANIFEST);
    let good = std::fs::read_to_string(&path).unwrap();
    let newer = good.replace("\"version\": 1", "\"version\": 99");
    let outside = good.replace("gf2/b/vfx/smoke_puff.bin", "../../evil.bin");
    assert!(newer != good && outside != good);
    for bad in ["{\"format\": \"doc", newer.as_str(), outside.as_str()] {
        std::fs::write(&path, bad).unwrap();
        let error = unpack_into(&game, &all, out.path(), false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("nothing is written"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        assert_eq!(std::fs::read(&vfx).unwrap(), b"mine");
    }
}

/// A06-04: a pack wrote over what was edited in the workspace meanwhile.
#[test]
fn a_pack_keeps_the_edits_of_the_workspace() {
    let dir = sample_game();
    let game = GameInstance::open(dir.path()).unwrap();
    let out = tempfile::tempdir().unwrap();
    let all = unpack::select(&game, &[], &[]).unwrap();
    unpack_into(&game, &all, out.path(), false).unwrap();
    let key: crate::workspace::ResourceKey = "gf2/a:lh2:00000010".parse().unwrap();
    let json = out.path().join("gf2/a/lh2/00000010.json");
    let text = std::fs::read_to_string(&json).unwrap();
    let stream = game.find_stream("gf2/a").unwrap();
    let in_workspace = |ws: &Workspace| {
        StringTable::parse(&ws.data(&key).unwrap().unwrap())
            .unwrap()
            .strings[0]
            .clone()
    };
    let edit = |row: usize, new: &str| {
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let mut table = StringTable::parse(&ws.current_data(&game, stream, 0).unwrap()).unwrap();
        table.strings[0][row] = new.into();
        ws.set_string_table(&game, stream, 0, &table).unwrap();
    };
    let dir_of_ws = Workspace::default_dir(game.root());
    let open = || Workspace::open(&dir_of_ws).unwrap();
    let options = PackOptions::default();

    edit(0, "Hello from the editor");
    std::fs::write(&json, text.replace("Goodbye", "Farewell")).unwrap();
    let error = unpack::pack(&game, out.path(), &options)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("conflict") && error.contains("--take-files"),
        "{error}"
    );
    assert_eq!(in_workspace(&open())[0], "Hello from the editor");
    let dry = PackOptions {
        dry_run: true,
        ..PackOptions::default()
    };
    let report = unpack::pack(&game, out.path(), &dry).unwrap();
    assert!(report.warnings[0].contains("conflict"));
    // Asked for, the file wins; an undo brings the edit back.
    let take = PackOptions {
        take_files: true,
        ..PackOptions::default()
    };
    unpack::pack(&game, out.path(), &take).unwrap();
    assert_eq!(in_workspace(&open()), ["Hello Don", "Farewell"]);
    // What the pack itself left there is no edit: the file goes on.
    std::fs::write(&json, text.replace("Goodbye", "Good night")).unwrap();
    unpack::pack(&game, out.path(), &options).unwrap();
    assert_eq!(in_workspace(&open())[1], "Good night");
    open().undo().unwrap();
    std::fs::write(&json, text.replace("Goodbye", "So long")).unwrap();
    unpack::pack(&game, out.path(), &options).unwrap();
    assert_eq!(in_workspace(&open())[1], "So long");
    // An edit made after the pack stays while the file does not change.
    edit(0, "Later");
    let report = unpack::pack(&game, out.path(), &options).unwrap();
    assert!(report.changed.is_empty() && report.warnings[0].contains("the edit stays"));
    assert_eq!(in_workspace(&open()), ["Later", "So long"]);
}
