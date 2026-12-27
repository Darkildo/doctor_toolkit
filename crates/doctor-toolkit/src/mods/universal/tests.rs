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
    let chunk = crate::resource::lua::compile_for_game(b"return 1", b"script.lua").unwrap();
    add("gf2/script".into(), b"lua", 21, &chunk);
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

fn addition(hash: u32) -> Op {
    Op::Add {
        hash: Hash32(hash),
        texts: vec![Text {
            language: "0".into(),
            text: format!("hello-{hash}"),
        }],
    }
}

#[test]
fn regional_choices_apply_on_the_base_and_never_appear_as_data_choices() {
    let dir = tempfile::tempdir().unwrap();
    let games = DataEdition::ALL.map(|kind| game(&dir.path().join(kind.id()), kind));
    let raw = dir.path().join("base.zip");
    let input = dir.path().join("options.zip");
    let output = dir.path().join("universal.zip");
    package(&raw, &games[0], addition(11));
    let mut archive = ModArchive::open(&raw).unwrap();
    let mut m = archive.manifest().clone();
    let mut extra = m.resources[0].clone();
    let base = tables(&games[0], DataEdition::Ntsc).unwrap();
    let Delta::Lh2(doc) = Delta::parse(&archive.read_payload(&extra.payload).unwrap()).unwrap()
    else {
        panic!()
    };
    extra.original = Blob::of(&delta::lh2::apply(&doc, &base["en"].base).unwrap().data);
    let payload = Delta::Lh2(StringsDelta {
        format: 1,
        kind: delta::Kind::Lh2,
        ops: vec![addition(22)],
    })
    .to_bytes();
    extra.payload = Blob::of(&payload);
    m.variants.push(VariantGroup {
        id: "style".into(),
        name: "Style".into(),
        default: vec!["plain".into()],
        variants: vec![
            Variant {
                id: "plain".into(),
                name: "Plain".into(),
                ..Default::default()
            },
            Variant {
                id: "more".into(),
                name: "More".into(),
                resources: vec![extra],
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    m.format_version = m.required_version();
    write_package(&input, &m, None, |b| {
        if *b == Blob::of(&payload) {
            Ok(payload.clone())
        } else {
            archive.read_payload(b)
        }
    })
    .unwrap();
    let translations = BTreeMap::from([(
        "ru".to_owned(),
        BTreeMap::from([("00000016".to_owned(), "Ещё".to_owned())]),
    )]);
    let reports = build(&games, &input, &output, &translations).unwrap();
    assert!(
        reports
            .iter()
            .all(|r| r.trials == 2 && r.format_version == EXTENDED)
    );
    let mut output_zip = ModArchive::open(&output).unwrap();
    output_zip.verify().unwrap();
    let m = output_zip.manifest().clone();
    assert_eq!(m.format_version, EXTENDED);
    assert!(ModManifest::parse_up_to(&m.to_json().unwrap(), FORMAT).is_err());
    let mut duplicate = m.clone();
    let more = &mut duplicate.variants[1].variants[1];
    let conflict = more.regional["pal"][0].clone();
    more.resources.push(conflict);
    assert!(duplicate.validate().is_err());
    let mut incomplete = m.clone();
    incomplete.variants[1].variants[1].regional.remove("pal");
    assert!(incomplete.validate().is_err());
    let mut outdated = m.clone();
    outdated.format_version = FORMAT;
    assert!(outdated.validate().is_err());
    let info = crate::mods::file_info(&output).unwrap();
    assert_eq!(info.variants.len(), 1);
    assert_eq!(info.variants[0].id, "style");
    for (game, kind) in games.iter().zip(DataEdition::ALL) {
        let selected = m.for_data(game.root()).unwrap();
        assert_eq!(selected.variants.len(), 1);
        assert_eq!(selected.variants[0].default, ["plain"]);
        assert_eq!(selected.format_version, super::super::VARIANTS_VERSION);
        let more = &selected.variants[0].variants[1];
        assert!(more.regional.is_empty());
        for (code, table) in tables(game, kind).unwrap() {
            let mut data = table.base;
            for (extra, resources) in [(false, &selected.resources), (true, &more.resources)] {
                let r = resources.iter().find(|r| r.key == table.key).unwrap();
                assert_eq!(r.original, Blob::of(&data));
                let Delta::Lh2(doc) =
                    Delta::parse(&output_zip.read_payload(&r.payload).unwrap()).unwrap()
                else {
                    panic!()
                };
                data = delta::lh2::apply(&doc, &data).unwrap().data;
                let strings = StringTable::parse(&data).unwrap();
                assert_eq!(strings.texts(11).unwrap(), ["hello-11"]);
                if extra {
                    assert_eq!(
                        strings.texts(22).unwrap(),
                        [if code == "ru" { "Ещё" } else { "hello-22" }]
                    );
                } else {
                    assert!(strings.texts(22).is_none());
                }
            }
        }
        let choice = BTreeMap::from([("style".into(), vec!["more".into()])]);
        let mut manager = ModManager::open(game).unwrap();
        manager
            .install_file_with(game, &output, true, &choice)
            .unwrap();
        assert_eq!(manager.get(&m.id).unwrap().choice, choice);
    }
}

#[test]
fn universal_lua_survives_export_and_native_code_still_requires_consent() {
    use crate::{
        mods::{ModText, native},
        resource::lua,
    };
    let dir = tempfile::tempdir().unwrap();
    let games = [
        game(&dir.path().join("source"), DataEdition::Ntsc),
        game(&dir.path().join("target"), DataEdition::Pal),
    ];
    let raw = dir.path().join("raw.zip");
    let input = dir.path().join("lua.zip");
    let output = dir.path().join("universal.zip");
    package(&raw, &games[0], addition(11));
    let mut m = ModArchive::open(&raw).unwrap().manifest().clone();
    let original = original(&games[0], "gf2/script").unwrap();
    let (mut key, stock) = only(&original, lua::TYPE_LUA).unwrap();
    key.stream = "gf2/script".into();
    let source = b"return 2";
    let compiled = lua::compile_for_game(source, b"script.lua").unwrap();
    let script = ModText {
        key: key.clone(),
        file: "scripts/gf2/script/script.lua".into(),
        text: Blob::of(source),
    };
    m.script_texts.push(script.clone());
    m.resources[0] = ModResource {
        key,
        original: Blob::of(&stock),
        payload: Blob::of(&compiled),
        delta: None,
        ..m.resources[0].clone()
    };
    m.format_version = m.required_version();
    write_package(&input, &m, None, |blob| {
        Ok(if *blob == script.text {
            source.to_vec()
        } else {
            compiled.clone()
        })
    })
    .unwrap();
    build(&games, &input, &output, &Translations::new()).unwrap();
    let mut archive = ModArchive::open(&output).unwrap();
    assert_eq!(archive.read_text(&script).unwrap().unwrap(), source);
    let mut m = archive.manifest().clone();
    assert_eq!(m.format_version, EXTENDED);
    // The test executable cannot run real modules. Use the same native
    // test host as the manager to exercise staging and the consent record.
    let dll = native::tests::dll("addon");
    m.native = Some(
        native::ModNative::of_modules(&[("addon.asi".into(), dll.clone())], None, false).unwrap(),
    );
    let with_code = dir.path().join("code.zip");
    write_package(&with_code, &m, None, |blob| {
        Ok(if *blob == script.text {
            source.to_vec()
        } else if *blob == Blob::of(&dll) {
            dll.clone()
        } else {
            compiled.clone()
        })
    })
    .unwrap();
    let game = &games[1];
    let mut manager = native::tests::open(game, &native::tests::host(dir.path()));
    manager.install_file(game, &with_code, true).unwrap();
    assert_eq!(
        native::consent(&manager, &m.id).unwrap(),
        native::Consent::Unasked
    );
    assert!(!game.root().join("scripts/addon.asi").exists());
    let export = dir.path().join("export.zip");
    manager.export(&m.id, &export).unwrap();
    let mut exported = ModArchive::open(&export).unwrap();
    exported.verify().unwrap();
    assert_eq!(exported.read_text(&script).unwrap().unwrap(), source);
    assert_eq!(exported.manifest().native, m.native);
    assert_eq!(exported.read_payload(&Blob::of(&dll)).unwrap(), dll);
    assert!(!exported.manifest().is_universal());

    // A real preflight on the deliberately unsupported game executable
    // must stop publication, including when the ASI is optional.
    let rejected = dir.path().join("previous.zip");
    fs::write(&rejected, b"previous").unwrap();
    let fail = build(&games, &export, &rejected, &Translations::new()).unwrap_err();
    assert!(fail.to_string().contains("preflight failed"), "{fail}");
    assert_eq!(fs::read(&rejected).unwrap(), b"previous");

    // A matching SHA-256 cannot turn arbitrary bytes into a valid ASI.
    let invalid = dir.path().join("invalid.zip");
    let bytes = b"invalid module";
    let mut bad = m.clone();
    bad.native.as_mut().unwrap().modules[0].payload = Blob::of(bytes);
    write_package(&invalid, &bad, None, |blob| {
        Ok(if *blob == script.text {
            source.to_vec()
        } else if *blob == Blob::of(bytes) {
            bytes.to_vec()
        } else {
            compiled.clone()
        })
    })
    .unwrap();
    assert!(manager.install_file(game, &invalid, true).is_err());
    assert_eq!(manager.get(&m.id).unwrap().manifest.native, m.native);
    assert_eq!(
        native::consent(&manager, &m.id).unwrap(),
        native::Consent::Unasked
    );
}
