use super::*;
use crate::container::ustream::{FileHeader, ResourceHeader, Storage, StreamLayout, StreamWriter};
use crate::io::Endian;
use crate::work::Work;

fn game(dir: &Path) -> GameInstance {
    let source = dir.join("game");
    fs::create_dir(&source).unwrap();
    let mut writer = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    writer
        .push_resource(&ResourceHeader::default(), &[17; 8000], Storage::Raw)
        .unwrap();
    writer
        .push_resource(&ResourceHeader::default(), &[9; 100], Storage::RefPack)
        .unwrap();
    let data = writer.finish();
    fs::write(source.join("a.str"), &data).unwrap();
    fs::write(source.join("B.STR"), &data).unwrap();
    GameInstance::open(source).unwrap()
}

#[test]
fn shared_blocks_restore_original_files_after_source_moves() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let saved = fs::read(game.root().join("a.str")).unwrap();
    let layout = StreamLayout::parse(&saved).unwrap();
    let bytes = layout.stored_size(0) + layout.stored_size(1);
    let path = tmp.path().join("db");
    let db = Database::build(&game, &path).unwrap();
    assert_eq!(db.stats().streams, 2);
    assert_eq!(db.stats().original_bytes, 2 * saved.len() as u64);
    assert_eq!(
        db.stats().packed_bytes,
        bytes as u64 + file_len(&path.join(INDEX_FILE)).unwrap()
    );
    assert_eq!(fs::read_dir(&path).unwrap().count(), 5);
    fs::rename(game.root(), tmp.path().join("moved")).unwrap();
    let db = Database::open(&path).unwrap();
    assert_eq!(db.files()[0].rel_path, "B.STR");
    assert_eq!(db.read("a.str").unwrap(), saved);
    assert!(db.read("absent.str").is_err());
    db.verify().unwrap();
    let out = tmp.path().join("restore");
    db.extract(&out).unwrap();
    for file in db.files() {
        assert_eq!(fs::read(out.join(&file.rel_path)).unwrap(), saved);
    }
}

#[test]
fn preserves_noncanonical_prefix_fill_and_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let path = game.root().join("a.str");
    let mut data = fs::read(&path).unwrap();
    *data.last_mut().unwrap() = 0xff;
    data[4..8].copy_from_slice(&16u32.to_le_bytes());
    data.splice(12..12, *b"test");
    data.extend([0; 3]);
    fs::write(&path, &data).unwrap();
    let db = Database::build(
        &GameInstance::open(game.root()).unwrap(),
        &tmp.path().join("db"),
    )
    .unwrap();
    assert_eq!(db.read("a.str").unwrap(), data);
}

#[test]
fn keeps_source_and_existing_destinations_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let path = tmp.path().join("db");
    assert!(Database::build(&game, &game.root().join("db")).is_err());
    assert!(!game.root().join("db").exists());
    let db = Database::build(&game, &path).unwrap();
    assert!(Database::build(&game, &path).is_err());
    assert!(db.extract(&path.join("nested")).is_err());
    assert!(db.extract(game.root()).is_err());
    let marker = tmp.path().join("marker");
    fs::write(&marker, "keep").unwrap();
    assert!(db.extract(&marker).is_err());
    assert_eq!(fs::read(marker).unwrap(), b"keep");
    db.verify().unwrap();
}

#[test]
fn cancellation_and_build_failure_remove_temporary_data() {
    let tmp = tempfile::tempdir().unwrap();
    let game = game(tmp.path());
    let path = tmp.path().join("db");
    let work = Work::cancelled_at(2);
    assert!(matches!(
        work.run(|| Database::build(&game, &path)),
        Err(Error::Cancelled)
    ));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    let db = Database::build(&game, &path).unwrap();
    let work = Work::cancelled_at(2);
    assert!(matches!(
        work.run(|| db.extract(&tmp.path().join("out"))),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        Work::cancelled_at(1).run(|| db.verify()),
        Err(Error::Cancelled)
    ));
    fs::write(game.root().join("a.str"), b"broken").unwrap();
    assert!(Database::build(&game, &tmp.path().join("other")).is_err());
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
}

#[test]
fn invalid_index_and_truncated_or_extended_zlib_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("db");
    Database::build(&game(tmp.path()), &dir).unwrap();
    let path = dir.join(INDEX_FILE);
    let original = fs::read(&path).unwrap();
    let mut bytes = original.clone();
    bytes[20] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(Database::open(&dir).is_err());
    for length in [original.len() - 1, original.len() + 1] {
        let mut bytes = original.clone();
        bytes.resize(length, 0);
        let hash = Sha256::digest(&bytes[40..]);
        bytes[8..40].copy_from_slice(&hash);
        fs::write(&path, bytes).unwrap();
        assert!(Database::open(&dir).is_err());
    }
}

#[test]
fn corrupt_pack_fails_before_extraction_is_published() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db");
    let db = Database::build(&game(tmp.path()), &path).unwrap();
    let file = pack(&path, 0);
    let mut bytes = fs::read(&file).unwrap();
    bytes[0] ^= 1;
    fs::write(&file, &bytes).unwrap();
    assert!(db.verify().is_err());
    assert!(db.read("a.str").is_err());
    assert!(db.virtual_stream("a.str").is_err());
    let out = tmp.path().join("out");
    assert!(db.extract(&out).is_err());
    assert!(!out.exists());
    fs::write(file, &bytes[1..]).unwrap();
    assert!(Database::open(&path).is_err());
    assert!(db.verify().is_err());
}

#[test]
fn rejects_unsafe_paths_and_invalid_recipe_ranges() {
    for name in [
        "",
        "../evil.str",
        "a/../evil.toc",
        "/absolute.str",
        "C:x.str",
        "x\\foo.str",
        "x//file.str",
        "a/./b.str",
        "a. /b.str",
        "a/con.toc",
        "foo/LpT².str",
        "folder. /bad.toc",
        "not-a-stream.exe",
    ] {
        assert!(index::validate_path(name).is_err(), "{name}");
    }
    for recipe in [
        vec![0, 0, 0, 0, 0],
        vec![7, 1, 0, 0, 0],
        vec![0, 1, 0, 0, 0],
        vec![1, 1, 0, 0, 0],
        vec![index::ZERO, 2, 0, 0, 0],
        [vec![1, 1, 0, 0, 0], vec![255; 8]].concat(),
    ] {
        let file = Entry {
            rel_path: "a.str".into(),
            len: 1,
            sha256: [0; 32],
            recipe,
        };
        assert!(index::visit(&file, &[1; PACKS], |_, _| Ok(())).is_err());
    }
}

#[test]
fn live_reads_non_sequential_ranges_composes_patch_and_rolls_back() {
    use crate::container::ustream::{Replacement, rebuild};
    use doctor_toolkit_live::resources::{ReadAt, compose_files};
    let temp = tempfile::tempdir().unwrap();
    let game = game(temp.path());
    let original = fs::read(game.root().join("a.str")).unwrap();
    let db = Database::build(&game, &temp.path().join("db")).unwrap();
    let mut reader = db.virtual_stream("a.str").unwrap();
    let len = original.len();
    assert_eq!(reader.len(), Some(len as u64));
    assert!(!reader.read_at(u64::MAX, &mut [0]));
    assert!(!reader.read_at(len as u64, &mut [0]));
    assert!(reader.read_at(len as u64, &mut []));
    for at in (0..len).step_by(113).rev() {
        let mut buf = vec![0xff; (len - at).min(777)];
        assert!(reader.read_at(at as u64, &mut buf));
        assert_eq!(buf, &original[at..at + buf.len()]);
    }
    let layout = StreamLayout::parse(&original).unwrap();
    let edits = [Replacement {
        index: 0,
        data: &[51; 9001],
        storage: Storage::Raw,
    }];
    let (patch, _) =
        crate::workspace::deploy::resource_patch(&original, &layout, &edits, &[], None).unwrap();
    let mut bytes = patch.as_slice();
    let (_, _, composed) = compose_files(&mut reader, &mut bytes).unwrap();
    assert_eq!(
        composed.to_vec(&mut reader, &mut bytes).unwrap(),
        rebuild(&original, &layout, &edits).unwrap()
    );
    let mut restored = vec![0; len];
    assert!(reader.read_at(0, &mut restored));
    assert_eq!(restored, original);
}
