//! New characters on the game: `npc::create` makes the made man the first
//! `examples/crew/new-crew-member.sh` made step by step, and characters of
//! every role pass `npc::check`.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value as Json, json};

use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::hash::sdbm;
use doctor_toolkit::level::{Location, TYPE_SIMGROUP, edit};
use doctor_toolkit::npc::{self, CharacterSpec, Status};
use doctor_toolkit::outfit;
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::resource::simgroup::Value;
use doctor_toolkit::workspace::Workspace;

/// What the old script (commit 161fab5) recorded, in the form of
/// [`describe`]. To make it again: run that script on a clean game and this
/// test with `DOCTOR_NPC_SCRIPT_WS` naming its workspace.
const GOLDEN: &str = include_str!("npc_script.json");

/// The defaults of the script.
fn script_man() -> CharacterSpec {
    serde_json::from_value(json!({
        "id": "dcrew",
        "base": "NPC_CRW_0006",
        "name": { "text": "Sal Dottore", "translations": { "ru": "Сэл Доктор" } },
        "look": { "mix": { "name": "doctor", "first": "havana", "second": "miami" } },
        "role": {
            "kind": "crew", "specialties": ["medic", "arsonist"], "rank": 3, "licence": 2,
            "biography": {
                "text": "Sal patched up half of Queens before he joined the family. A made man of the doctor_toolkit example.",
                "translations": { "ru": "Сэл подлатал пол-Квинса, прежде чем пришёл в семью. Человек чести из примера doctor_toolkit." },
            },
        },
        "place": { "stream": "gf2/queens", "position": [-508.0, 6.63, -246.0], "delay": 10.0 },
        "health": 3500.0,
    }))
    .unwrap()
}

/// What a workspace adds: the new objects of the SimGroups it changes with
/// the GUIDs of new objects written as `<class>`, the new texts, and the new
/// preset items with the sets that may use them. The interface files, which
/// the script did not touch, are [`portraits`].
fn describe(game: &GameInstance, index: &ResourceIndex, ws: &Workspace) -> Json {
    let mut groups = Vec::new();
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut looks = Vec::new();
    for change in ws.changes() {
        let key = &change.key;
        if key.type_id == sdbm(b"apx") {
            continue;
        }
        let stream = game.find_stream(&key.stream).unwrap();
        let e = index
            .entries
            .iter()
            .find(|e| {
                e.stream as usize == stream
                    && e.header.type_id == key.type_id
                    && e.header.ids == key.ids
            })
            .unwrap();
        let at = Location {
            stream,
            resource: e.resource as usize,
        };
        let file = game.open_stream(stream).unwrap();
        let (old, new) = (
            file.resource_data(at.resource).unwrap(),
            ws.current_data(game, stream, at.resource).unwrap(),
        );
        if key.type_id == TYPE_SIMGROUP {
            let count = doctor_toolkit::resource::simgroup::SimGroup::parse(&old)
                .unwrap()
                .objects
                .len();
            groups.push((
                key.stream.clone(),
                count,
                edit::current_group(game, ws, at).unwrap(),
            ));
        } else if key.type_id == sdbm(b"lh2") {
            let (old, new) = (
                StringTable::parse(&old).unwrap(),
                StringTable::parse(&new).unwrap(),
            );
            for (k, hash) in new.hashes.iter().enumerate() {
                if old.find(*hash).is_none() {
                    let list = texts.entry(format!("{hash:08x}")).or_default();
                    list.push(format!("{}: {}", key.stream, new.strings[0][k]));
                }
            }
        } else {
            let db = |ws| {
                outfit::find_db(game, ws, stream, "player")
                    .unwrap()
                    .unwrap()
                    .1
            };
            let (old, new) = (db(None), db(Some(ws)));
            for (p, preset) in new.presets.iter().enumerate() {
                for (i, item) in preset
                    .items
                    .iter()
                    .enumerate()
                    .skip(old.presets[p].items.len())
                {
                    let sets: Vec<&str> = new
                        .sets
                        .iter()
                        .filter(|s| {
                            s.presets
                                .iter()
                                .any(|c| c.preset == p && c.items.contains(&i))
                        })
                        .map(|s| s.name.as_str())
                        .collect();
                    looks.push(json!({ "preset": preset.name, "item": item, "sets": sets }));
                }
            }
            assert_eq!(old.sets.len(), new.sets.len());
        }
    }
    let new_guids: BTreeMap<[u8; 16], String> = groups
        .iter()
        .flat_map(|(_, count, g)| &g.objects[*count..])
        .map(|o| (o.guid.0, format!("<{}>", o.class_name().unwrap())))
        .collect();
    let mut objects = Vec::new();
    for (stream, count, g) in &groups {
        for o in &g.objects[*count..] {
            let mut attrs = BTreeMap::new();
            for p in g.object_packets(o) {
                let class = p
                    .class_name
                    .map_or_else(|| p.class.to_string(), str::to_owned);
                for a in &p.attrs {
                    let value = match &a.value {
                        Value::Guid(v) => new_guids.get(&v.0).cloned().unwrap_or(v.to_string()),
                        Value::Matrix(m) => format!("at {:?}", &m[3][..3]),
                        v => v.to_string(),
                    };
                    attrs.insert(format!("{class}.{}", a.index), value);
                }
            }
            objects.push(json!({
                "stream": stream, "class": o.class_name(), "flags": [o.flags, o.flags2],
                "links": o.links, "attrs": attrs,
            }));
        }
    }
    for list in texts.values_mut() {
        list.sort();
    }
    json!({ "objects": objects, "texts": texts, "looks": looks })
}

fn open() -> Option<(Arc<GameInstance>, ResourceIndex, tempfile::TempDir)> {
    let game = Arc::new(GameInstance::open(&super::game_dir()?).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{:?}", errors.first());
    Some((game, index, tempfile::tempdir().unwrap()))
}

/// The interface files a workspace changes and how often each has the
/// portrait label of the man with the name's text `name`.
fn portraits(game: &GameInstance, ws: &Workspace, name: &str) -> Vec<(String, String, usize)> {
    let label = format!("\0p{}\0", doctor_toolkit::hash::string_id(name)).into_bytes();
    let mut out = Vec::new();
    for change in ws.changes().filter(|c| c.key.type_id == sdbm(b"apx")) {
        let stream = game.find_stream(&change.key.stream).unwrap();
        for title in ["shared", "hud"] {
            let Ok((_, apx)) = doctor_toolkit::apx_edit::find(game, ws, stream, title) else {
                continue;
            };
            let movie = &apx.block(*b"apti").unwrap().data;
            let count = movie.windows(label.len()).filter(|w| *w == label).count();
            let entry = (change.key.stream.clone(), title.to_owned(), count);
            if count > 0 && !out.contains(&entry) {
                out.push(entry);
            }
        }
    }
    out.sort();
    out
}

/// The one operation of `npc::create` records what the script recorded in
/// some twenty: the same texts and look, and the same objects. The
/// differences are in the three objects of the place, which are new ones
/// and not copies of the recruit of `heidi/high/terrain04`: the requester
/// does not keep the number of the building of that recruit, the spawn
/// point has no rotation of the copied one.
#[test]
fn the_made_man_of_the_script() {
    let Some((game, index, dir)) = open() else {
        return;
    };
    if let Some(old) = std::env::var_os("DOCTOR_NPC_SCRIPT_WS") {
        let ws = Workspace::for_game(&game, Some(old.as_ref())).unwrap();
        let text = serde_json::to_string_pretty(&describe(&game, &index, &ws)).unwrap();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus/npc_script.json");
        std::fs::write(path, text + "\n").unwrap();
        return;
    }
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    npc::create(&game, &index, &mut ws, &script_man(), &|_| false).unwrap();
    assert_eq!(ws.head(), 1);
    // The portrait is new: the script left the default one.
    let portraits = portraits(&game, &ws, "name_npc_crw_dcrew");
    let files: Vec<(&str, &str)> = portraits
        .iter()
        .map(|(stream, title, _)| (stream.as_str(), title.as_str()))
        .collect();
    assert_eq!(
        files,
        [
            ("gf2/frontend", "shared"),
            ("gf2/globals_global", "hud"),
            ("gf2/globals_global", "shared"),
        ]
    );
    let made = describe(&game, &index, &ws);
    let mut script: Json = serde_json::from_str(GOLDEN).unwrap();
    let requester = script["objects"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|o| o["class"] == "SpecificNpcRequester")
        .unwrap();
    let building = requester["attrs"]
        .as_object_mut()
        .unwrap()
        .remove("NPCRequester.0");
    assert_eq!(building, Some(json!("16")));
    for what in ["texts", "looks"] {
        assert_eq!(made[what], script[what], "{what}");
    }
    let (a, b) = (
        made["objects"].as_array().unwrap(),
        script["objects"].as_array().unwrap(),
    );
    assert_eq!(a.len(), b.len());
    for (made, script) in a.iter().zip(b) {
        assert_eq!(made, script);
    }
}

/// A character of every other role in New York: each stands on the ground
/// with all his parts, and the same place ten metres up is a problem.
#[test]
fn characters_of_every_role_pass_the_check() {
    let Some((game, index, dir)) = open() else {
        return;
    };
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let spec = |id: &str, base: &str, role: Json, position: [f32; 3]| -> CharacterSpec {
        serde_json::from_value(json!({
            "id": id, "base": base, "role": role, "name": { "text": id },
            "place": { "stream": "gf2/queens", "position": position },
        }))
        .unwrap()
    };
    let at = [-508.0, 6.63, -246.0];
    let characters = [
        spec("walker", "NPC_LWD_0432", json!({ "kind": "passerby" }), at),
        spec("smoker", "NPC_WRK_0001", json!({ "kind": "standing" }), at),
        spec(
            "seller",
            "NPC_MER_0001",
            json!({ "kind": "trader", "goods": [
                { "item": "weapon_automatic_level_01", "price": 1500 }, { "item": "health_pack", "price": 200 } ] }),
            at,
        ),
        spec(
            "guard",
            "NPC_CCR_0001",
            json!({ "kind": "enemy", "attack": true }),
            at,
        ),
        spec(
            "flier",
            "NPC_LWD_0432",
            json!({ "kind": "passerby" }),
            [at[0], at[1] + 10.0, at[2]],
        ),
    ];
    for spec in &characters {
        let made = npc::create(&game, &index, &mut ws, spec, &|_| false)
            .unwrap_or_else(|e| panic!("{}: {e}", spec.id));
        let checked = npc::check(&game, &index, &ws, &made.designer_name, &[]).unwrap();
        for item in &checked.items {
            let expected = match (item.what, spec.id.as_str()) {
                ("ground", _) if !cfg!(feature = "walk") => Status::NotChecked,
                ("ground", "flier") => Status::Problem,
                _ => Status::Ok,
            };
            assert_eq!(item.status, expected, "{}: {item:?}", spec.id);
        }
        println!("{}: {:#?}", spec.id, checked.items);
    }
    assert_eq!(ws.head(), characters.len());
}

/// A conversation made for a trader made just before: his `ChangeNPCSettings`
/// names no character, only the message of his `SpawnPoint`; the voice of
/// the new lines is found through it.
#[test]
fn a_new_trader_gets_a_conversation() {
    use doctor_toolkit::dialogue::{Catalog, create};
    let Some((game, index, dir)) = open() else {
        return;
    };
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let spec: CharacterSpec = serde_json::from_value(json!({
        "id": "seller", "base": "NPC_MER_0003", "name": { "text": "Seller" },
        "role": { "kind": "trader", "goods": [{ "item": "health_pack", "price": 200 }] },
        "place": { "stream": "gf2/queens", "position": [-505.0, 6.6, -250.0] },
    }))
    .unwrap();
    let made = npc::create(&game, &index, &mut ws, &spec, &|_| false).unwrap();
    let settings = made
        .objects
        .iter()
        .find(|o| o.class == "ChangeNPCSettings")
        .unwrap();
    let catalog = Catalog::build_with(&game, Some(&ws), &|_, _| {}).unwrap();
    let script: create::Script = serde_json::from_value(json!({
        "name": "doctor_shop",
        "nodes": [
            { "who": "npc", "say": "What do you need?" },
            { "options": [{ "text": "First aid", "to": "a" }, { "text": "Nothing", "to": "end" }] },
            { "id": "a", "who": "npc", "say": "Here.", "result": 1, "next": "end" },
        ],
        "start": { "group": "gf2/queens#6", "object": settings.object },
    }))
    .unwrap();
    let talk = create::create(&game, &index, &mut ws, &catalog, &script, &|_| false).unwrap();
    assert_eq!(talk.recorded.issues, []);
    assert_eq!(talk.recorded.lines.len(), 2);
    // "Talk", not "Extort", also when he is made with the conversation.
    let mut other: CharacterSpec = spec.clone();
    other.id = "seller2".into();
    other.dialogue = Some(talk.stream.clone());
    npc::create(&game, &index, &mut ws, &other, &|_| false).unwrap();
    let group = edit::current_group(
        &game,
        &ws,
        Location {
            stream: game.find_stream("gf2/queens").unwrap(),
            resource: 6,
        },
    )
    .unwrap();
    let settings = sdbm(b"changenpcsettings");
    let actions: Vec<_> = group
        .objects
        .iter()
        .filter(|o| o.class == settings)
        .filter(|o| group.attr(o, settings, 27) == Some(&Value::String(talk.path.clone())))
        .map(|o| group.attr(o, settings, 26).cloned())
        .collect();
    assert_eq!(actions, vec![Some(Value::Int(2)); 2]);
    let staged = ws.stage(&game).unwrap();
    let all = catalog.updated(&staged, Some(&ws)).unwrap();
    let users = all.usages_of(all.find("doctor_shop").unwrap());
    assert_eq!(users.len(), 2);
    assert_eq!(
        all.character_of(&users[0]).unwrap().guid.to_string(),
        made.anchors.template
    );
}

/// The place of game-bench.md §86 where a trader could not be talked to, and
/// the one where he could.
#[test]
fn the_armoured_car_of_queens_is_found() {
    let Some((game, index, dir)) = open() else {
        return;
    };
    let ws = Workspace::for_game(&game, Some(&dir.path().join("cars"))).unwrap();
    let near = |position: [f32; 3]| {
        doctor_toolkit::npc::obstacles(&game, &index, &ws, "gf2/queens", position).unwrap()
    };
    let bad = near([-505.0, 6.66, -250.0]);
    assert_eq!(bad.len(), 1, "{bad:?}");
    assert_eq!(bad[0].stream, "gf2/queens/local/genna/medium/zone15");
    assert!(
        bad[0].everywhere() && (bad[0].distance - 4.82).abs() < 0.05,
        "{bad:?}"
    );
    assert_eq!(near([-511.0, 6.63, -263.0]), []);
}
