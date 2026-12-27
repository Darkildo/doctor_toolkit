//! Missions made from a description in the real game: the same as the script
//! of the first example made, and a larger one that plays through.

use std::collections::BTreeMap;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::hash::string_id;
use doctor_toolkit::mission::{
    self, CheckpointSpec, Fail, Goal, GoalKind, MissionSpec, Place, Repeat, Reward, Signal, Start,
    Text,
};
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::resource::simgroup::SimGroup;
use doctor_toolkit::resource::variabledictionary::VariableDictionary;
use doctor_toolkit::workspace::Workspace;
use serde_json::{Value as Json, json};

use super::game_dir;

fn script_mission() -> MissionSpec {
    let text = |t: &str, ru: &str| Text {
        text: t.into(),
        translations: BTreeMap::from([("ru".to_owned(), ru.to_owned())]),
    };
    MissionSpec {
        id: "dq".into(),
        title: "Doctor quest - go to the marked place".into(),
        level: "gf2/queens".into(),
        checkpoint: Some(CheckpointSpec {
            number: 105,
            chapter: 4,
        }),
        stream: None,
        routes: Vec::new(),
        rescue: None,
        start: Start::Load { delay: 30.0 },
        goals: vec![Goal {
            waves: Vec::new(),
            on_complete: None,
            text: text("Go to the marked place", "Дойдите до отмеченного места"),
            kind: GoalKind::Reach(Place::at([-500.0, 6.6, -248.0])),
        }],
        complete: Some(text("Doctor quest complete", "Задание доктора выполнено")),
        reward: Reward::default(),
        fail: None,
        repeat: Repeat::Always,
        next: None,
        variable: Some("77d00001".into()),
    }
}

/// An object as the fixture has it.
fn object(group: &SimGroup, index: usize) -> Json {
    let o = &group.objects[index];
    let packets: Vec<Json> = group
        .object_packets(o)
        .map(|p| {
            let attrs: serde_json::Map<String, Json> = p
                .attrs
                .iter()
                .map(|a| {
                    let v = serde_json::to_value(&a.value).unwrap();
                    (a.index.to_string(), v["value"].clone())
                })
                .collect();
            json!({"class": p.class_name, "count": p.attr_count, "attrs": attrs})
        })
        .collect();
    json!({"class": o.class_name(), "flags": [o.flags, o.flags2], "packets": packets})
}

/// Numbers of the two sides are compared as `f32`, the way the game has them.
fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => {
            x.as_f64().unwrap() as f32 == y.as_f64().unwrap() as f32
        }
        (Json::Array(x), Json::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|other| same(v, other)))
        }
        _ => a == b,
    }
}

/// What differs from the script on purpose:
///
/// - the checkpoint has no matrix: the script left the one of its template
///   (checkpoint 325), most checkpoints of the game have none;
/// - the box can be entered again and is switched off by the end, and the
///   end can come again: with `max_fires` 1 of the script the mission started
///   again after a death could not be done a second time;
/// - after a restart the goal waits until the player is back, as in the
///   missions of the game: a relay and an `AndEventGate` more, at the end. The
///   script's delayed message was lost during the respawn (game-bench.md §73).
fn change_on_purpose(old: &mut Json) {
    fn edit(object: &mut Json, class: &str, change: impl FnOnce(&mut Json)) {
        let packets = object["packets"].as_array_mut().unwrap();
        let packet = packets.iter_mut().find(|p| p["class"] == class).unwrap();
        change(&mut packet["attrs"]);
    }
    let objects = old["objects"].as_array_mut().unwrap();
    edit(&mut objects[0], "CSystemCommands", |a| {
        a.as_object_mut().unwrap().remove("1");
    });
    edit(&mut objects[7], "TriggerBase", |a| {
        a["2"] = json!("dq_reached");
        a["6"] = json!(-1);
    });
    edit(&mut objects[10], "MultiManager", |a| a["1"] = json!(-1));
    let restart = objects.iter_mut().find(|o| {
        let packets = o["packets"].as_array().unwrap();
        packets.iter().any(|p| p["attrs"]["0"] == "dq_restarted")
    });
    edit(restart.unwrap(), "MultiManager", |a| {
        a["0"] = json!("dq_returned")
    });
}

#[test]
fn a_mission_is_what_the_script_made() {
    let Some(dir) = game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let index = game.build_index(|_| {}).0;
    let ws_dir =
        std::env::temp_dir().join(format!("doctor_toolkit_mission_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ws_dir);
    let mut ws = Workspace::create(&ws_dir, &game).unwrap();
    let made = mission::create(&game, &index, &mut ws, &script_mission(), &|_| false).unwrap();
    assert_eq!(ws.head(), 1);
    assert_eq!(ws.len(), 6);

    let mut script: Json =
        serde_json::from_str(include_str!("../data/new-quest-1.4.2.json")).unwrap();
    change_on_purpose(&mut script);
    let stream = game.find_stream("gf2/queens").unwrap();
    let at = |type_id: u32| {
        index
            .entries
            .iter()
            .find(|e| e.stream as usize == stream && e.header.type_id == type_id)
            .unwrap()
            .resource as usize
    };
    let simgroup: usize = made.group.rsplit_once('#').unwrap().1.parse().unwrap();
    assert_eq!(simgroup, 6);
    let group = SimGroup::parse(&ws.current_data(&game, stream, simgroup).unwrap()).unwrap();
    let old = script["objects"].as_array().unwrap();
    assert_eq!(made.objects.len(), old.len() + 2);
    let added: Vec<&str> = made.objects[old.len()..].iter().map(|o| o.class).collect();
    assert_eq!(added, ["MultiManager", "AndEventGate"]);
    for (n, (expected, new)) in old.iter().zip(&made.objects).enumerate() {
        assert_eq!(new.object, 268 + n);
        let got = object(&group, new.object);
        assert!(same(expected, &got), "object {n}:\n{expected:#}\n{got:#}");
    }

    let dict = at(string_id("variabledictionary"));
    let dict = VariableDictionary::parse(&ws.current_data(&game, stream, dict).unwrap()).unwrap();
    let new = dict.variables.iter().find(|v| v.name == "dq_done").unwrap();
    assert_eq!(serde_json::to_value(new).unwrap(), script["variable"]);
    assert!(!dict.variables.iter().any(|v| v.name == "dq_state"));

    let tables = doctor_toolkit::text::language_tables(&game, &index).unwrap();
    assert_eq!(tables.len(), 4);
    for t in tables {
        let table =
            StringTable::parse(&ws.current_data(&game, t.stream, t.resource).unwrap()).unwrap();
        for (name, texts) in script["strings"].as_object().unwrap() {
            let at = table.find(string_id(name)).unwrap();
            assert_eq!(table.strings[0][at], texts["en"].as_str().unwrap());
        }
    }

    let report = mission::check(&game, &index, Some(&ws), "dq").unwrap();
    assert!(report.ok(), "{:#?}", report.findings);

    // A second one with everything, beside it and in a stream of its own.
    let mut full = script_mission();
    full.id = "dqb".into();
    full.variable = None;
    full.checkpoint = Some(CheckpointSpec {
        number: 106,
        chapter: 4,
    });
    full.repeat = Repeat::Once;
    full.stream = Some("gf2/queens/doctor_quest".into());
    full.start = Start::Signal(Signal {
        message: "checkpoint_104_started".into(),
        ..Signal::default()
    });
    full.goals.push(Goal {
        waves: Vec::new(),
        on_complete: None,
        text: Text::new("Take the venue"),
        kind: GoalKind::Own {
            venue: 26,
            family: mission::PLAYER_FAMILY.into(),
            marker: Some([-480.0, 6.6, -248.0]),
        },
    });
    full.reward = Reward {
        money: Some(5000),
        weapons: mission::WEAPONS.iter().map(|w| w.0.to_owned()).collect(),
    };
    full.fail = Some(Fail {
        text: Text::new("Too late"),
        time_limit: Some(180.0),
        signals: Vec::new(),
    });
    let before = mission::check::check_spec(&game, &index, Some(&ws), &full).unwrap();
    assert!(before.is_empty(), "{before:#?}");
    mission::create(&game, &index, &mut ws, &full, &|_| false).unwrap();
    assert_eq!(ws.head(), 2);
    let report = mission::check(&game, &index, Some(&ws), "dqb").unwrap();
    let bad: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.severity > mission::check::Severity::Note)
        .collect();
    assert!(bad.is_empty(), "{bad:#?}");
    let _ = std::fs::remove_dir_all(&ws_dir);
}

#[test]
fn bank_rescue_binds_to_the_installed_block_and_real_recruit() {
    use doctor_toolkit::level::{block, block_apply};
    let Some(dir) = game_dir() else { return };
    let game = std::sync::Arc::new(GameInstance::open(&dir).unwrap());
    let index = game.build_index(|_| {}).0;
    let ws_dir = std::env::temp_dir().join(format!("doctor_bank_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ws_dir);
    let mut ws = Workspace::create(&ws_dir, &game).unwrap();
    let file =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/blocks/bank.json");
    let plan = block::load(&file).unwrap();
    let mut spec = mission::templates::bank_rescue(&plan, 1).unwrap();
    let moved = [-465., 6.24, 86.25];
    if let GoalKind::Reach(place) = &mut spec.goals[1].kind {
        place.position = moved;
    }
    assert!(mission::check::check_spec(&game, &index, Some(&ws), &spec).is_err());
    let made = block_apply::create(&game, &index, &mut ws, &plan).unwrap();
    assert_eq!(made.stream, "gf2/queens/new/bank_demo");
    let checks = mission::check::check_spec(&game, &index, Some(&ws), &spec).unwrap();
    assert!(
        checks
            .iter()
            .all(|f| f.severity != mission::check::Severity::Error),
        "{checks:#?}"
    );
    mission::create(&game, &index, &mut ws, &spec, &|_| false).unwrap();
    assert_eq!(ws.head(), 2);
    let city = game.find_stream(&spec.level).unwrap();
    let actor = doctor_toolkit::npc::check(&game, &index, &ws, "NPC_CRW_VAULT_HOST", &[]).unwrap();
    let host = mission::parse_guid(&actor.template).unwrap();
    let mut links = vec![];
    let mut spawns = vec![];
    for e in index
        .entries
        .iter()
        .filter(|e| e.stream as usize == city && e.header.type_id == string_id("SimGroup"))
    {
        let group =
            SimGroup::parse(&ws.current_data(&game, city, e.resource as usize).unwrap()).unwrap();
        for o in &group.objects {
            use doctor_toolkit::resource::simgroup::Value;
            if o.class == string_id("HireCrewRelay")
                && matches!(group.attr(o,o.class,1),Some(Value::String(m)) if m=="vault_freed" || m=="vault_hide3")
            {
                assert_eq!(
                    group.attr(o, string_id("AttributeRelay"), 2),
                    Some(&Value::Guid(host))
                );
                let Some(Value::Int(flags)) = group.attr(o, o.class, 2) else {
                    panic!("missing escort flags")
                };
                links.push(*flags);
            }
            if o.class == string_id("TriggerBox")
                && matches!(group.attr(o,string_id("TriggerBase"),4),Some(Value::String(m)) if m=="vault_host_out")
            {
                let filter = string_id("TriggerFilter");
                assert_eq!(group.attr(o, filter, 1), Some(&Value::Guid(host)));
                assert_eq!(group.attr(o, filter, 0), Some(&Value::Int(0x88)));
                assert_eq!(group.transform(o).unwrap()[3][..3], [-446., 6.24, 86.]);
                links.push(0x88);
            }
            if o.class == string_id("SpawnPoint")
                && matches!(group.attr(o,o.class,6),Some(doctor_toolkit::resource::simgroup::Value::String(m)) if m == "vault_host_spawned")
            {
                spawns.push(group.transform(o).unwrap()[3][..3].to_vec());
            }
        }
    }
    assert_eq!(spawns, [moved.to_vec()]);
    links.sort_unstable();
    assert_eq!(links, [0x88, 0x10000, 0x20000]);
    let report = mission::check(&game, &index, Some(&ws), &spec.id).unwrap();
    assert!(report.ok(), "{:#?}", report.findings);
    ws.undo().unwrap();
    assert_eq!(ws.head(), 1);
    assert!(ws.new_stream(&made.stream).is_some());
    ws.redo().unwrap();
    assert!(
        mission::check(&game, &index, Some(&ws), &spec.id)
            .unwrap()
            .ok()
    );
    ws.undo().unwrap();
    ws.undo().unwrap();
    assert!(ws.is_empty());
    let _ = std::fs::remove_dir_all(&ws_dir);
}

#[test]
fn business_missions_bind_to_the_entrance_and_watch_the_owner() {
    use doctor_toolkit::mission::templates::{BusinessTask, business};
    use doctor_toolkit::npc::families::influence::Map;
    let Some(dir) = game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let index = game.build_index(|_| {}).0;
    let ws_dir = std::env::temp_dir().join(format!("doctor_business_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ws_dir);
    let mut ws = Workspace::create(&ws_dir, &game).unwrap();
    let map = Map::read(&game, &ws).unwrap();
    let mut count = 0;
    for site in &map.sites {
        if site.starting_defense().is_none() {
            assert!(business(site, BusinessTask::Capture).is_err());
            continue;
        }
        count += 1;
        for task in [BusinessTask::Capture, BusinessTask::Defend] {
            let spec = business(site, task).unwrap();
            assert!(spec.rescue.is_none() && spec.checkpoint.is_none());
            assert_eq!(spec.goals[0].marker(), site.entrance);
            assert_eq!(spec.start, Start::Place(Place::at(site.entrance.unwrap())));
            let run = mission::rehearse(
                &spec,
                mission::Trial {
                    retake: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(run.reached && !run.failed, "{} {:?}", spec.id, run.messages);
            if task == BusinessTask::Defend {
                let trigger = spec.message("hold1");
                assert_eq!(
                    run.messages
                        .iter()
                        .filter(|(_, name)| name == &trigger)
                        .count(),
                    2
                );
            }
            if site.id == 16 {
                let before = ws.head();
                assert!((site.entrance.unwrap()[1] - 7.3).abs() < 0.1);
                mission::create(&game, &index, &mut ws, &spec, &|_| false).unwrap();
                assert_eq!(ws.head(), before + 1);
                let report = mission::check(&game, &index, Some(&ws), &spec.id).unwrap();
                assert!(report.ok(), "{:#?}", report.findings);
            }
        }
    }
    assert_eq!(count, 41);
    assert_eq!(ws.head(), 2);
    ws.undo().unwrap();
    ws.undo().unwrap();
    assert!(ws.is_empty());
    let _ = std::fs::remove_dir_all(&ws_dir);
}
