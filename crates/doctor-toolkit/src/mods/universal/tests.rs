use std::fs;

use super::*;
use crate::{
    container::ustream::{FileHeader, Storage, StreamLayout, StreamWriter},
    io::Endian,
    mods::{ModDelta, ModGame, ModInfo, ModManager, package::write_package},
    profile::GameProfile,
    testing,
};

fn game(root: &Path, edition: DataEdition) -> GameInstance {
    fs::create_dir_all(root.join("gf2/text")).unwrap();
    fs::create_dir_all(root.join("text")).unwrap();
    fs::write(root.join("godfather2.exe"), b"MZ same executable").unwrap();
    let tag = if edition == DataEdition::Pal {
        "pal_en"
    } else {
        "ntsc_en"
    };
    fs::write(
        root.join("text/localetable.txt"),
        format!("7\n123\n{tag}\n"),
    )
    .unwrap();
    let mut list = Vec::new();
    let mut add = |path: String, tag: &[u8], id: u32, data: &[u8]| {
        let mut writer = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
        writer
            .push_resource(&testing::header(tag, [id; 4]), data, Storage::Raw)
            .unwrap();
        let data = writer.finish();
        fs::write(root.join(format!("{path}.str")), &data).unwrap();
        list.push((path, StreamLayout::parse(&data).unwrap().total_data_size()));
    };
    let mut lhr = String::from("2\n");
    for (i, s) in edition.streams().enumerate() {
        let lang = ["en", "es", "ss", "ll", "ru", "pl", "nl", "cs"][i];
        let path = format!("gf2/text/{s}");
        lhr.push_str(&format!("{lang}\n{path}\n0\n"));
        let data = testing::sample_table([lang, "unchanged"])
            .to_bytes()
            .unwrap();
        add(path, b"lh2", u32::from_str_radix(s, 16).unwrap(), &data);
    }
    for path in ["gf2/frontend", "gf2/globals_global"] {
        add(path.to_owned(), b"lhr", 8, lhr.as_bytes());
    }
    let entries = list
        .iter()
        .map(|(p, s)| (p.as_str(), *s))
        .collect::<Vec<_>>();
    fs::write(root.join("gf2/global.toc"), testing::toc_bytes(&entries)).unwrap();
    GameInstance::open(root).unwrap()
}

fn package(path: &Path, game: &GameInstance, op: Op) {
    let mut manifest = ModManifest::new(
        &ModInfo {
            id: "test-editions".into(),
            name: "Hello".into(),
            version: "1.0.0".into(),
            ..Default::default()
        },
        ModGame {
            profile: GameProfile::GF2_PC.name.into(),
            executable_size: None,
            executable_sha256: None,
            editions: vec![],
        },
    );
    let source = tables(game, DataEdition::Ntsc).unwrap();
    let table = &source["en"];
    let bytes = Delta::Lh2(StringsDelta {
        format: 1,
        kind: delta::Kind::Lh2,
        ops: vec![op],
    })
    .to_bytes();
    manifest.resources.push(ModResource {
        key: table.key.clone(),
        original: Blob::of(&table.base),
        payload: Blob::of(&bytes),
        delta: Some(ModDelta {
            kind: delta::Kind::Lh2,
            format: 1,
        }),
        added: None,
        removed: false,
        storage: Default::default(),
        label: String::new(),
    });
    manifest.format_version = manifest.required_version();
    write_package(path, &manifest, None, |_| Ok(bytes.clone())).unwrap();
}

#[test]
fn package_is_selected_by_data_and_only_additions_are_localized() {
    let dir = tempfile::tempdir().unwrap();
    let games = DataEdition::ALL.map(|kind| game(&dir.path().join(kind.id()), kind));
    let input = dir.path().join("input.zip");
    let output = dir.path().join("result.zip");
    package(
        &input,
        &games[0],
        Op::Add {
            hash: Hash32(11),
            texts: vec![Text {
                language: "0".into(),
                text: "Save".into(),
            }],
        },
    );
    let translations = BTreeMap::from([(
        "ru".to_owned(),
        BTreeMap::from([("0000000b".to_owned(), "Спасти".to_owned())]),
    )]);
    let exe = games[1].root().join("godfather2.exe");
    for destination in [&input, &exe, &dir.path().join("game.str")] {
        assert!(build(&games, &input, destination, &translations).is_err());
    }
    assert_eq!(fs::read(exe).unwrap(), b"MZ same executable");
    let json = dir.path().join("dict.json");
    fs::write(&json, serde_json::to_vec(&translations).unwrap()).unwrap();
    assert_eq!(read_translations(&json).unwrap(), translations);
    let reports = build(&games, &input, &output, &translations).unwrap();
    assert_eq!(reports.len(), 3);
    let mut archive = ModArchive::open(&output).unwrap();
    let manifest = archive.manifest().clone();
    assert!(ModManifest::parse_up_to(&manifest.to_json().unwrap(), 9).is_err());
    let mut limited = manifest.clone();
    limited.variants[0].variants.pop();
    assert!(limited.for_data(games[2].root()).is_err());
    for (game, kind) in games.iter().zip(DataEdition::ALL) {
        let tables = tables(game, kind).unwrap();
        let selected = manifest.for_data(game.root()).unwrap();
        assert_eq!(selected.resources.len(), tables.len());
        assert!(selected.variants.is_empty());
        for (code, table) in tables {
            let resource = selected
                .resources
                .iter()
                .find(|r| r.key == table.key)
                .unwrap();
            let Delta::Lh2(doc) =
                Delta::parse(&archive.read_payload(&resource.payload).unwrap()).unwrap()
            else {
                panic!()
            };
            let applied = delta::lh2::apply(&doc, &table.base).unwrap();
            let result = StringTable::parse(&applied.data).unwrap();
            assert_eq!(result.texts(1).unwrap(), [code.as_str()]);
            assert_eq!(
                result.texts(11).unwrap(),
                [if code == "ru" { "Спасти" } else { "Save" }]
            );
        }
        let mut manager = ModManager::open(game).unwrap();
        assert!(
            manager
                .install_file(game, &output, true)
                .unwrap()
                .issues
                .is_empty()
        );
        assert!(manager.get("test-editions").unwrap().choice.is_empty());
        assert!(!manager.review_update(&output).unwrap().unwrap().is_change());
        assert!(
            manager
                .choose(
                    "test-editions",
                    &BTreeMap::from([(GROUP.to_owned(), vec!["pal".into()])])
                )
                .is_err()
        );
    }
}

#[test]
fn conflicting_text_and_ambiguous_data_keep_previous_output() {
    let root = tempfile::tempdir().unwrap();
    let games = [
        game(&root.path().join("source"), DataEdition::Ntsc),
        game(&root.path().join("target"), DataEdition::Pal),
    ];
    let input = root.path().join("input.zip");
    let output = root.path().join("output.zip");
    fs::write(&output, b"previous").unwrap();
    package(
        &input,
        &games[0],
        Op::Set {
            hash: Hash32(1),
            language: "0".into(),
            old: Some("different".into()),
            text: "mine".into(),
        },
    );
    assert!(
        build(&games, &input, &output, &Translations::new())
            .unwrap_err()
            .to_string()
            .contains("original text differs")
    );
    assert_eq!(fs::read(&output).unwrap(), b"previous");
    fs::remove_file(games[1].root().join("gf2/text/456ad2f0.str")).unwrap();
    assert!(
        build(&games, &input, &output, &Translations::new())
            .unwrap_err()
            .to_string()
            .contains("incomplete")
    );
    assert_eq!(fs::read(&output).unwrap(), b"previous");
}
