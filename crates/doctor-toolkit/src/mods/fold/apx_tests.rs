//! Interface files of several mods: crew members with portraits and a mod
//! of the interface, together in any order.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::super::manager::ModApplyOptions;
use super::super::package::ModArchive;
use super::super::*;
use super::tests::info;
use crate::game::ResourceIndex;
use crate::hash::{sdbm, string_id};
use crate::npc::{CharacterSpec, Crew, Look, Mix, Portrait, Role, Text};
use crate::resource::apx::AptFile;
use crate::resource::delta::Kind;
use crate::resource::partsdb::PartsDb;
use crate::testing::{self, GLOBALS, PORTRAIT};
use crate::workspace::tests::snapshot;

fn game() -> (tempfile::TempDir, GameInstance, ResourceIndex) {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    testing::write_languages(dir.path()).unwrap();
    testing::write_extra_streams(dir.path()).unwrap();
    testing::write_characters(dir.path()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    (dir, game, index)
}

/// The resources of `type_id` in the globals, as the game files have them.
fn resources(game: &GameInstance, type_id: u32) -> Vec<(usize, Vec<u8>)> {
    let file = game
        .open_stream(game.find_stream(GLOBALS).unwrap())
        .unwrap();
    (0..file.layout().resources.len())
        .filter(|&i| file.layout().resources[i].header.type_id == type_id)
        .map(|i| (i, file.resource_data(i).unwrap()))
        .collect()
}

fn interface(game: &GameInstance) -> Vec<AptFile> {
    let files = resources(game, sdbm(b"apx"));
    files
        .iter()
        .map(|(_, data)| AptFile::parse(data).unwrap())
        .collect()
}

fn build(ws: &Workspace, temp: &Path, id: &str) -> PathBuf {
    let out = temp.join(format!("{id}.zip"));
    let report = build_from_workspace(ws, &info(id, "1.0"), None, None, &out).unwrap();
    // The strings of the miniature game are less than a delta of them.
    let whole = |n: &&String| n.contains("is in the mod whole") && !n.contains(":lh2:");
    assert_eq!(report.notes.iter().find(whole), None);
    assert_eq!(report.format_version, SHARED_VERSION);
    out
}

/// A mod with one new crew member; `picture`: the colour of his portrait.
fn man(
    (game, index): (&GameInstance, &ResourceIndex),
    temp: &Path,
    id: &str,
    picture: Option<u8>,
) -> PathBuf {
    let portrait = picture.map(|value| {
        let image = temp.join(format!("{id}.png"));
        let rgba = [value, value, value, 255].repeat(32 * 40);
        let png = crate::resource::pixels::encode_png(32, 40, &rgba).unwrap();
        fs::write(&image, png).unwrap();
        Portrait { image, icon: None }
    });
    let text = |text: &str| Text {
        text: text.into(),
        translations: BTreeMap::new(),
    };
    let spec = CharacterSpec {
        id: id.into(),
        base: testing::CHARACTERS[0].into(),
        name: Some(text(id)),
        look: Look {
            mix: Some(Mix {
                name: format!("{id}_look"),
                first: "plain".into(),
                second: "fancy".into(),
            }),
            ..Look::default()
        },
        role: Role::Crew(Crew {
            specialties: vec!["medic".into()],
            rank: 3,
            licence: 1,
            biography: None,
            portrait,
            join_after: None,
        }),
        place: None,
        health: None,
        weapon: None,
        dialogue: None,
    };
    let mut ws = Workspace::for_game(game, Some(&temp.join(format!("ws-{id}")))).unwrap();
    crate::npc::create(game, index, &mut ws, &spec, &|_| false).unwrap();
    build(&ws, temp, id)
}

/// A mod that changes the interface: a picture and a text in every file.
fn skin(game: &GameInstance, temp: &Path) -> PathBuf {
    let mut ws = Workspace::for_game(game, Some(&temp.join("ws-skin"))).unwrap();
    let stream = game.find_stream(GLOBALS).unwrap();
    for (index, data) in resources(game, sdbm(b"apx")) {
        let mut file = AptFile::parse(&data).unwrap();
        let mut texture = file.textures().unwrap().remove(1);
        texture.data.fill(0x77);
        file.set_texture(1, &texture).unwrap();
        file.retarget_text("menu_start", "skin_start").unwrap();
        ws.set_resource(game, stream, index, file.to_bytes().unwrap(), "Skin")
            .unwrap();
    }
    build(&ws, temp, "skin")
}

fn label(id: &str) -> String {
    format!("p{}", string_id(&format!("name_npc_crw_{id}")))
}

/// Everything the three mods do is in the game.
fn all_there(game: &GameInstance) {
    let files = interface(game);
    assert_eq!(files.len(), 2);
    for file in files {
        let textures = file.textures().unwrap();
        let shown = |name: &str| file.picture_texture(name).unwrap().map(|t| &textures[t]);
        assert_eq!(textures.len(), 3);
        assert!(textures[1].data.iter().all(|&b| b == 0x77));
        let refs: Vec<_> = file.text_references().into_iter().map(|r| r.2).collect();
        assert_eq!(refs, ["skin_start"]);
        // `sal` has his own picture, `nino` that of the man he is made after.
        let own = shown(&label("sal")).unwrap();
        assert_eq!(own.header.name, "3");
        assert_eq!(own.rgba(0).unwrap().2[0], 0xC6);
        assert_eq!(shown(&label("nino")).unwrap().header.name, "1");
        assert_eq!(shown(PORTRAIT).unwrap().header.name, "1");
    }
    let db = PartsDb::parse(&resources(game, sdbm(b"partsdb"))[0].1).unwrap();
    let mut looks: Vec<&str> = db.presets[0]
        .items
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    looks.sort_unstable();
    assert_eq!(looks, ["fancy", "nino_look", "plain", "sal_look"]);
    for set in &db.sets {
        let mut items = set.presets[0].items.clone();
        items.sort_unstable();
        assert_eq!(items, [0, 1, 2, 3], "{}", set.name);
    }
}

#[test]
fn two_crew_members_and_an_interface_mod_are_together_in_any_order() {
    let (dir, game, index) = game();
    let pristine = snapshot(dir.path());
    let temp = tempfile::tempdir().unwrap();
    let at = (&game, &index);
    let files = [
        man(at, temp.path(), "sal", Some(0xC6)),
        man(at, temp.path(), "nino", None),
        skin(&game, temp.path()),
    ];
    let mut mods = ModManager::open(&game).unwrap();
    for file in &files {
        mods.install_file(&game, file, true).unwrap();
    }
    for order in [
        ["sal", "nino", "skin"],
        ["sal", "skin", "nino"],
        ["nino", "sal", "skin"],
        ["nino", "skin", "sal"],
        ["skin", "sal", "nino"],
        ["skin", "nino", "sal"],
    ] {
        for (k, id) in order.iter().enumerate() {
            mods.move_mod(id, k).unwrap();
        }
        assert!(mods.check(&game).unwrap().is_empty(), "{order:?}");
        let mut conflicts = mods.conflicts(&game, true).unwrap();
        conflicts.retain(|c| c.key.type_id != sdbm(b"lh2"));
        assert!(conflicts.is_empty(), "{order:?}: {conflicts:?}");
        mods.apply(&game, ModApplyOptions::default()).unwrap();
        all_there(&game);
    }
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);
}

#[test]
fn an_interface_mod_is_version_8_and_two_pictures_of_one_place_conflict() {
    let (_dir, game, _) = game();
    let temp = tempfile::tempdir().unwrap();
    let one = skin(&game, temp.path());
    let archive = ModArchive::open(&one).unwrap();
    let manifest = archive.manifest().clone();
    assert!(manifest.resources.iter().all(|r| {
        r.delta
            .is_some_and(|d| (d.kind, d.format) == (Kind::Apx, 1))
    }));
    let error = ModManifest::parse_up_to(&manifest.to_json().unwrap(), 7)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Update Open Mod Manager"), "{error}");

    let stream = game.find_stream(GLOBALS).unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("ws-two"))).unwrap();
    let (index, data) = resources(&game, sdbm(b"apx")).remove(1);
    let mut file = AptFile::parse(&data).unwrap();
    let mut texture = file.textures().unwrap().remove(1);
    texture.data.fill(0x55);
    file.set_texture(1, &texture).unwrap();
    ws.set_resource(&game, stream, index, file.to_bytes().unwrap(), "Two")
        .unwrap();
    let two = build(&ws, temp.path(), "two");
    let mut mods = ModManager::open(&game).unwrap();
    for file in [&one, &two] {
        mods.install_file(&game, file, true).unwrap();
    }
    let conflicts = mods.conflicts(&game, true).unwrap();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(conflicts[0].mods, ["skin", "two"]);
    assert_eq!(
        conflicts[0].elements,
        ["texture `2`: it was another picture already"]
    );
}
