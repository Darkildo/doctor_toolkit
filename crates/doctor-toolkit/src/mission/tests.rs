use std::path::{Path, PathBuf};

use super::check::{Kind, Severity};
use super::*;
use crate::game::{GameInstance, ResourceIndex};
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::{SimGroup, Value};
use crate::resource::variabledictionary::VariableDictionary;
use crate::testing;
use crate::workspace::{ApplyOptions, Workspace};

struct Kit {
    root: PathBuf,
    game: GameInstance,
    index: ResourceIndex,
    ws: Workspace,
}

impl Kit {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "doctor_toolkit_mission_{name}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        testing::write_game(&root).unwrap();
        testing::write_languages(&root).unwrap();
        testing::write_extra_streams(&root).unwrap();
        testing::write_city(&root).unwrap();
        if name == "rescue" {
            testing::write_characters(&root).unwrap();
        }
        let (game, index) = open(&root);
        let ws = Workspace::create(root.join("ws"), &game).unwrap();
        Self {
            root,
            game,
            index,
            ws,
        }
    }

    fn create(&mut self, spec: &MissionSpec) -> Result<Created> {
        create(&self.game, &self.index, &mut self.ws, spec, &|_| false)
    }

    fn check(&self, id: &str) -> Report {
        check(&self.game, &self.index, Some(&self.ws), id).unwrap()
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn open(root: &Path) -> (GameInstance, ResourceIndex) {
    let game = GameInstance::open(root).unwrap();
    let index = game.build_index(|_| {}).0;
    (game, index)
}

fn reach(text: &str, x: f32) -> Goal {
    Goal {
        waves: Vec::new(),
        on_complete: None,
        text: Text::new(text),
        kind: GoalKind::Reach(Place::at([x, 1.0, 5.0])),
    }
}

fn signal(message: &str) -> Signal {
    Signal {
        message: message.into(),
        ..Signal::default()
    }
}

/// One place to reach in the story, done once.
fn simple() -> MissionSpec {
    MissionSpec {
        id: "dq".into(),
        title: "Doctor quest".into(),
        level: testing::CITY.into(),
        checkpoint: Some(CheckpointSpec {
            number: 105,
            chapter: 4,
        }),
        stream: None,
        routes: Vec::new(),
        rescue: None,
        start: Start::Load { delay: 30.0 },
        goals: vec![reach("Go there", 10.0)],
        complete: Some(Text::new("Done")),
        reward: Reward::default(),
        fail: None,
        repeat: Repeat::Once,
        next: None,
        variable: None,
    }
}

/// Every kind of goal, reward and failure.
fn full() -> MissionSpec {
    MissionSpec {
        goals: vec![
            reach("Go there", 10.0),
            Goal {
                waves: Vec::new(),
                on_complete: None,
                text: Text::new("Take the bakery"),
                kind: GoalKind::Own {
                    venue: 26,
                    family: PLAYER_FAMILY.into(),
                    marker: Some([20.0, 1.0, 5.0]),
                },
            },
            Goal {
                waves: Vec::new(),
                on_complete: None,
                text: Text::new("Talk to him"),
                kind: GoalKind::Signal {
                    signal: signal("checkpoint_104_started"),
                    marker: Some([30.0, 1.0, 5.0]),
                },
            },
        ],
        reward: Reward {
            money: Some(5000),
            weapons: vec![testing::PISTOL_GUID.into()],
        },
        fail: Some(Fail {
            text: Text::new("Too late"),
            time_limit: Some(120.0),
            signals: vec![signal("checkpoint_109_started")],
        }),
        ..simple()
    }
}

fn codes(report: &Report, severity: Severity) -> Vec<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.severity == severity)
        .map(|f| f.kind.parts().0)
        .collect()
}

#[test]
fn a_mission_is_one_operation_that_can_be_undone() {
    let mut kit = Kit::new("one");
    let made = kit.create(&full()).unwrap();
    assert_eq!(kit.ws.head(), 1);
    assert_eq!(
        kit.ws.undo_label(),
        Some("Create the mission dq: Doctor quest")
    );
    // The text table, the dictionary and the SimGroup.
    assert_eq!(kit.ws.len(), 3);
    assert_eq!(made.group, "gf2/queens#1");
    assert_eq!(made.objects[0].class, "Checkpoint");
    // The checkpoints of the city stay in front.
    assert_eq!(made.objects[0].object, 2);

    let stream = kit.game.find_stream(testing::CITY).unwrap();
    let dict =
        VariableDictionary::parse(&kit.ws.current_data(&kit.game, stream, 0).unwrap()).unwrap();
    let done = dict.variables.iter().find(|v| v.name == "dq_done").unwrap();
    assert_eq!((done.kind, done.value), (1, 0));
    assert_eq!(done.hash.to_string(), made.variable.1);
    let state = dict
        .variables
        .iter()
        .find(|v| v.name == "dq_state")
        .unwrap();
    assert_eq!(state.kind, 0, "the state is not for saves");
    assert!(dict.variables.is_sorted_by_key(|v| v.hash.0));

    // The money is a copy of the game's item with the amount.
    let group = SimGroup::parse(&kit.ws.current_data(&kit.game, stream, 1).unwrap()).unwrap();
    let item = string_id("Item");
    let cash = &group.objects[made.object("Item").unwrap().object];
    assert_eq!(group.attr(cash, item, 4), Some(&Value::Int(5000)));

    kit.ws.undo().unwrap();
    assert!(kit.ws.is_empty());
    kit.ws.redo().unwrap();
    assert_eq!(kit.ws.len(), 3);
}

#[test]
fn a_refused_mission_leaves_nothing() {
    let mut kit = Kit::new("refused");
    let mut taken = simple();
    taken.checkpoint = Some(CheckpointSpec {
        number: 109,
        chapter: 5,
    });
    let error = kit.create(&taken).unwrap_err().to_string();
    assert!(error.contains("109 is taken by `Story 109`"), "{error}");
    let mut nowhere = simple();
    nowhere.level = "gf2/nowhere".into();
    assert!(kit.create(&nowhere).is_err());
    // A level without a dictionary cannot remember a mission.
    let mut elsewhere = simple();
    elsewhere.level = testing::LEVEL.into();
    elsewhere.checkpoint = None;
    let error = kit.create(&elsewhere).unwrap_err().to_string();
    assert!(error.contains("no variable dictionary"), "{error}");
    assert_eq!(kit.ws.head(), 0);

    kit.create(&simple()).unwrap();
    let mut second = simple();
    second.checkpoint = Some(CheckpointSpec {
        number: 106,
        chapter: 4,
    });
    let error = kit.create(&second).unwrap_err().to_string();
    assert!(error.contains("already a mission `dq`"), "{error}");
    assert_eq!(kit.ws.head(), 1);
    // Two missions side by side.
    second.id = "dq2".into();
    kit.create(&second).unwrap();
    let ids: Vec<String> = missions(&kit.game, &kit.index, Some(&kit.ws))
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids, ["dq", "dq2"]);
}

#[test]
fn bad_descriptions_are_explained() {
    type Spoil = Box<dyn Fn(&mut MissionSpec)>;
    let cases: Vec<(&str, Spoil)> = vec![
        ("not a name for a mission", Box::new(|m| m.id = "2x".into())),
        ("1 to 6 goals", Box::new(|m| m.goals.clear())),
        (
            "goal 1 has no text",
            Box::new(|m| m.goals[0].text = Text::new(" ")),
        ),
        (
            "nothing fails the mission",
            Box::new(|m| {
                m.fail = Some(Fail {
                    text: Text::new("x"),
                    ..Fail::default()
                });
            }),
        ),
        (
            "is not a GUID",
            Box::new(|m| m.reward.weapons = vec!["pistol".into()]),
        ),
        ("more than zero", Box::new(|m| m.reward.money = Some(0))),
        (
            "a message is a word",
            Box::new(|m| m.start = Start::Signal(signal("two words"))),
        ),
        // It would start its own offer, over and over.
        (
            "uses the message `Dq_Offer` itself",
            Box::new(|m| {
                m.id = "dq".into();
                m.repeat = Repeat::Once;
                m.start = Start::Signal(signal("Dq_Offer"));
            }),
        ),
        // `checkpoint_104_started` and the like are the game's own.
        (
            "is a message of the game",
            Box::new(|m| m.id = "checkpoint_104".into()),
        ),
    ];
    for (expected, change) in cases {
        let mut spec = simple();
        change(&mut spec);
        let error = plan(&spec).unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
    }
}

#[test]
fn the_description_reads_back() {
    let spec = full();
    let json = serde_json::to_string_pretty(&spec).unwrap();
    assert_eq!(MissionSpec::from_json(&json).unwrap(), spec);
    let small = r#"{
        "id": "dq", "title": "Doctor quest", "level": "gf2/queens",
        "start": {"on": "signal", "message": "checkpoint_104_started", "npc": null},
        "goals": [
            {"do": "reach", "position": [1, 2, 3], "text": {"text": "Go", "translations": {"es": "Ve"}}},
            {"do": "own", "venue": 3, "text": {"text": "Take it"}}
        ]
    }"#;
    let spec = MissionSpec::from_json(small).unwrap();
    assert_eq!(spec.repeat, Repeat::Once);
    assert_eq!(spec.goals[0].marker(), Some([1.0, 2.0, 3.0]));
    assert_eq!(
        spec.goals[1].kind,
        GoalKind::Own {
            venue: 3,
            family: PLAYER_FAMILY.into(),
            marker: None
        }
    );
    let typo = small.replace("\"title\"", "\"titel\"");
    let error = MissionSpec::from_json(&typo).unwrap_err().to_string();
    assert!(error.contains("titel"), "{error}");
}

#[test]
fn a_whole_mission_plays_from_start_to_end() {
    let mut kit = Kit::new("whole");
    kit.create(&full()).unwrap();
    let report = kit.check("dq");
    assert_eq!(
        codes(&report, Severity::Error),
        Vec::<&str>::new(),
        "{:#?}",
        report.findings
    );
    assert_eq!(codes(&report, Severity::Warning), ["load-replaces-story"]);
    assert_eq!(report.title, "Doctor quest");
    assert_eq!(report.checkpoint, Some(105));
    let by: Vec<&str> = report
        .goals
        .iter()
        .map(|g| g.done_by.as_deref().unwrap_or("-"))
        .collect();
    assert!(by[0].starts_with("enter:"), "{by:?}");
    assert_eq!(by[1], "send:iNeoMsgBuildingChangedOwner");
    assert_eq!(by[2], "send:checkpoint_104_started");
    assert_eq!(report.goals[1].text, "Take the bakery");
    let notes = codes(&report, Severity::Note);
    for note in ["between", "save-restarts"] {
        assert!(notes.contains(&note), "{note}: {notes:?}");
    }
}

#[test]
fn an_ownership_goal_can_restart_after_its_timer_expires() {
    let mut kit = Kit::new("timed_takeover");
    let mut spec = full();
    spec.checkpoint = None;
    spec.start = Start::Place(Place::at([50.0, 1.0, 5.0]));
    spec.goals.remove(0);
    spec.fail.as_mut().unwrap().signals.clear();
    kit.create(&spec).unwrap();
    let report = kit.check("dq");
    assert!(report.ok(), "{:#?}", report.findings);
}

#[test]
fn a_mission_beside_the_story_starts_at_a_place() {
    let mut kit = Kit::new("side");
    let mut spec = full();
    spec.checkpoint = None;
    spec.start = Start::Place(Place::at([50.0, 1.0, 5.0]));
    let made = kit.create(&spec).unwrap();
    assert!(made.object("Checkpoint").is_none());
    let report = kit.check("dq");
    assert!(report.ok(), "{:#?}", report.findings);
    assert_eq!(codes(&report, Severity::Warning), Vec::<&str>::new());
    assert!(codes(&report, Severity::Note).contains(&"save-forgets"));

    // By a message, and the death of the player fails it: the game drops the
    // messages that wait when he is back.
    let mut told = spec.clone();
    told.id = "told".into();
    told.start = Start::Signal(signal("dq_go"));
    told.fail.as_mut().unwrap().signals = vec![signal("player_died")];
    kit.create(&told).unwrap();
    let report = kit.check("told");
    assert_eq!(codes(&report, Severity::Error), Vec::<&str>::new());

    // Again and again, when it is asked for.
    let mut again = spec.clone();
    again.id = "again".into();
    again.repeat = Repeat::Always;
    kit.create(&again).unwrap();
    let report = kit.check("again");
    assert!(report.ok(), "{:#?}", report.findings);
    assert_eq!(codes(&report, Severity::Warning), ["starts-again"]);
}

#[test]
fn a_mission_in_a_stream_of_its_own_needs_no_apply() {
    let mut kit = Kit::new("stream");
    let mut spec = full();
    spec.stream = Some("gf2/queens/doctor".into());
    let made = kit.create(&spec).unwrap();
    assert_eq!(kit.ws.head(), 1);
    assert!(kit.ws.new_stream("gf2/queens/doctor").unwrap().auto_load);
    assert_eq!(
        made.objects.iter().filter(|o| !o.own_stream).count(),
        1,
        "the checkpoint alone stays in the level"
    );
    let report = kit.check("dq");
    assert!(report.ok(), "{:#?}", report.findings);
    assert_eq!(report.groups.len(), 2);

    // The same from the staged workspace and after Apply.
    let staged = kit.ws.stage(&kit.game).unwrap();
    let index = staged.staged_index(&kit.index);
    let from_staged = check(&staged, &index, Some(&kit.ws), "dq").unwrap();
    assert_eq!(from_staged.findings, report.findings);
    kit.ws.apply(&kit.game, ApplyOptions::default()).unwrap();
    let (game, index) = open(&kit.root);
    let applied = check(&game, &index, Some(&kit.ws), "dq").unwrap();
    assert_eq!(applied.findings, report.findings);
    kit.ws.undo().unwrap();
    assert!(kit.ws.new_stream("gf2/queens/doctor").is_none());
}

/// The checks see a mission as it is now, not as it was made.
#[test]
fn a_broken_mission_is_found() {
    let mut kit = Kit::new("broken");
    let made = kit.create(&full()).unwrap();
    let stream = kit.game.find_stream(testing::CITY).unwrap();
    let edit = |kit: &mut Kit, change: &dyn Fn(&mut SimGroup)| {
        let data = kit.ws.current_data(&kit.game, stream, 1).unwrap();
        let mut group = SimGroup::parse(&data).unwrap();
        change(&mut group);
        kit.ws
            .set_resource(&kit.game, stream, 1, group.encode(), "break")
            .unwrap();
    };
    let find = |class: &str| made.object(class).unwrap().object;

    // A box nobody can enter.
    let box_ = find("TriggerBox");
    edit(&mut kit, &|g| {
        g.set_class_attr(box_, string_id("TriggerBase"), 1, None)
            .unwrap();
    });
    let report = kit.check("dq");
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == Kind::GoalUnreachable { goal: 1 }),
        "{:#?}",
        report.findings
    );
    kit.ws.undo().unwrap();

    // A text of nothing, a marker at the origin.
    let (objective, marker) = (find("UIHudObjective"), find("UIHudMiniMapMarker"));
    edit(&mut kit, &|g| {
        let class = string_id("UIHudObjective");
        g.set_class_attr(objective, class, 3, Some(Value::Int(77)))
            .unwrap();
        g.set_position(marker, [0.0; 3]).unwrap();
    });
    let report = kit.check("dq");
    let errors = codes(&report, Severity::Error);
    assert!(errors.contains(&"no-text"), "{errors:?}");
    assert!(errors.contains(&"not-placed"), "{errors:?}");
    kit.ws.undo().unwrap();

    // A failure that does not start the mission again, and one that does not
    // wait until the player is back: the game loses its delayed messages.
    let relay = |message: &str| {
        let data = kit.ws.current_data(&kit.game, stream, 1).unwrap();
        let g = SimGroup::parse(&data).unwrap();
        let hears = |o: usize| {
            g.attr(&g.objects[o], string_id("MultiManager"), 0)
                == Some(&Value::String(message.into()))
        };
        made.objects
            .iter()
            .find(|o| hears(o.object))
            .unwrap()
            .object
    };
    let (again, returned) = (relay("dq_again"), relay("dq_returned"));
    let at_once = Value::String("dq_again".into());
    for (object, trigger) in [(again, None), (returned, Some(at_once))] {
        edit(&mut kit, &|g| {
            g.set_class_attr(object, string_id("MultiManager"), 0, trigger.clone())
                .unwrap();
        });
        let errors = kit.check("dq");
        let errors = codes(&errors, Severity::Error);
        assert!(errors.contains(&"failure-stuck"), "{errors:?}");
        assert!(errors.contains(&"save-stuck"), "{errors:?}");
        kit.ws.undo().unwrap();
    }
}

#[test]
fn references_are_looked_up_before_the_mission_is_made() {
    let kit = Kit::new("refs");
    let mut spec = simple();
    spec.goals.push(Goal {
        waves: Vec::new(),
        on_complete: None,
        text: Text::new("Talk"),
        kind: GoalKind::Signal {
            signal: Signal {
                message: "nobody_sends_this".into(),
                npc: Some("00112233445566778899aabbccddeeff".into()),
                dialogue: Some("0823c6d1".into()),
            },
            marker: None,
        },
    });
    spec.reward.weapons = vec![testing::PISTOL_GUID.into(), "f".repeat(32)];
    let found = check::check_spec(&kit.game, &kit.index, Some(&kit.ws), &spec).unwrap();
    let codes: Vec<&str> = found.iter().map(|f| f.kind.parts().0).collect();
    assert_eq!(
        codes,
        [
            "no-dialogue",
            "no-object",
            "no-object",
            "never-sent",
            "load-replaces-story",
            "no-marker"
        ]
    );
}

#[test]
fn texts_go_into_the_languages() {
    let mut kit = Kit::new("texts");
    let mut spec = simple();
    spec.goals[0]
        .text
        .translations
        .insert("en".into(), "Go to the yard".into());
    spec.goals[0]
        .text
        .translations
        .insert("xx".into(), "Nowhere".into());
    let made = kit.create(&spec).unwrap();
    assert!(
        made.warnings.iter().any(|w| w.contains("xx")),
        "{:?}",
        made.warnings
    );
    let table = &crate::text::language_tables(&kit.game, &kit.index).unwrap()[0];
    let data = kit
        .ws
        .current_data(&kit.game, table.stream, table.resource)
        .unwrap();
    let table = StringTable::parse(&data).unwrap();
    let at = table.find(string_id("dq_objective")).unwrap();
    assert_eq!(table.strings[0][at], "Go to the yard");
    let at = table.find(string_id("dq_complete")).unwrap();
    assert_eq!(table.strings[0][at], "Done");
}

/// A message that is named after the mission and that nobody sends: waited
/// for from outside, as any other.
#[test]
fn a_message_of_a_script_is_waited_for() {
    let mut kit = Kit::new("script");
    let mut spec = simple();
    spec.goals.push(Goal {
        waves: Vec::new(),
        on_complete: None,
        text: Text::new("Wait"),
        kind: GoalKind::Signal {
            signal: signal("dq_call"),
            marker: None,
        },
    });
    kit.create(&spec).unwrap();
    let report = kit.check("dq");
    assert!(report.ok(), "{:#?}", report.findings);
    assert!(report.findings.iter().any(|f| f.kind
        == Kind::NeverSent {
            message: "dq_call".into()
        }));
    assert_eq!(report.goals[1].done_by.as_deref(), Some("send:dq_call"));
}

fn siege() -> MissionSpec {
    let mut spec = full();
    spec.checkpoint = None;
    spec.fail = None;
    spec.goals[2].kind = GoalKind::Hold {
        venue: 26,
        family: PLAYER_FAMILY.into(),
        seconds: 20.0,
        marker: Some([20., 1., 5.]),
    };
    spec.goals[2].on_complete = Some("release_crew".into());
    spec.goals[2].waves = [None, Some("phone_success".into())]
        .into_iter()
        .map(|call| Wave {
            filter: "5f9bc836c0f39f1e5045525259363338".into(),
            call,
            posts: vec![[20., 1., 5.], [22., 1., 5.]],
        })
        .collect();
    spec
}

#[test]
fn siege_rehearsal_runs_the_generated_graph_with_and_without_backup() {
    let spec = siege();
    let from_json = MissionSpec::from_json(&serde_json::to_string(&spec).unwrap()).unwrap();
    assert_eq!(spec, from_json);
    let r = rehearse(&spec, Trial::default()).unwrap();
    assert!(r.reached, "{:?}", r.messages);
    assert!(!r.messages.iter().any(|(_, m)| m == "dq_wave3_2"));
    let retake = rehearse(
        &spec,
        Trial {
            calls: true,
            retake: true,
            wait: 0,
            branches: 0,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(retake.reached, "{:?}", retake.messages);
    for m in ["dq_wave3_1", "dq_wave3_2", "dq_reached", "release_crew"] {
        assert_eq!(
            retake.messages.iter().filter(|(_, name)| name == m).count(),
            1,
            "{m}"
        );
    }
    let elapsed = |result: &Rehearsal| {
        result
            .messages
            .iter()
            .find(|(_, m)| m == "dq_reached")
            .unwrap()
            .0
    };
    assert!((elapsed(&retake) - elapsed(&r) - 30.).abs() < 0.2);
}

#[test]
fn siege_builds_one_unit_with_linked_spawns_and_passes_the_recorded_check() {
    let mut kit = Kit::new("siege");
    let made = kit.create(&siege()).unwrap();
    assert_eq!(kit.ws.head(), 1);
    let req: Vec<_> = made
        .objects
        .iter()
        .filter(|o| o.class == "FilteredNpcRequester")
        .collect();
    assert_eq!(req.len(), 2);
    let stream = kit.game.find_stream(testing::CITY).unwrap();
    let group = SimGroup::parse(&kit.ws.current_data(&kit.game, stream, 1).unwrap()).unwrap();
    let points: Vec<_> = made
        .objects
        .iter()
        .filter(|o| o.class == "SpawnPoint")
        .collect();
    assert_eq!(points.len(), 4);
    for (n, p) in points.iter().enumerate() {
        let attr = group.attr(&group.objects[p.object], string_id("SpawnPoint"), 0);
        assert_eq!(
            attr,
            Some(&Value::Guid(parse_guid(&req[n / 2].guid).unwrap()))
        );
    }
    let report = kit.check("dq");
    assert!(report.ok(), "{:?}", report.findings);
    kit.ws.undo().unwrap();
    assert_eq!(kit.ws.head(), 0);
}

#[test]
fn bad_calls_and_impossible_deadlines_do_not_pass_rehearsal() {
    let mut spec = siege();
    spec.goals[0].on_complete = Some("dq_done3".into());
    assert!(plan(&spec).is_err());
    spec.goals[0].on_complete = None;
    spec.goals[2].waves[0].posts.clear();
    assert!(plan(&spec).is_err());
    let mut spec = siege();
    spec.fail = Some(Fail {
        text: Text::new("Late"),
        time_limit: Some(10.),
        signals: vec![],
    });
    let r = rehearse(&spec, Trial::default()).unwrap();
    assert!(r.failed && !r.reached, "{:?}", r.messages);
}

#[test]
fn mission_routes_branch_merge_and_check_both_recorded_paths() {
    let mut spec = simple();
    spec.goals
        .extend([reach("Quiet", 20.), reach("Alarm", 30.), reach("Exit", 40.)]);
    spec.routes = vec![
        Route {
            from: 1,
            to: 3,
            when: Some("alarm".into()),
        },
        Route {
            from: 2,
            to: 4,
            when: None,
        },
    ];
    spec.goals[0].on_complete = Some("quiet_open".into());
    let spec = MissionSpec::from_json(&serde_json::to_string(&spec).unwrap()).unwrap();
    for branches in [0, 1] {
        let trial = Trial {
            branches,
            ..Default::default()
        };
        let result = rehearse(&spec, trial).unwrap();
        assert!(result.reached, "{:?}", result.messages);
        for (name, count) in [
            ("dq_goal2", u8::from(branches == 0)),
            ("quiet_open", u8::from(branches == 0)),
            ("dq_goal3", branches),
            ("dq_goal4", 1),
            ("dq_reached", 1),
        ] {
            assert_eq!(
                result.messages.iter().filter(|(_, m)| m == name).count(),
                count as usize,
                "{name}"
            );
        }
    }
    let mut kit = Kit::new("routes");
    kit.create(&spec).unwrap();
    let report = kit.check("dq");
    assert!(report.ok(), "{:?}", report.findings);
    assert!(report.goals.iter().all(|goal| goal.done_by.is_some()));
    let mut bad = spec.clone();
    bad.routes.remove(0);
    assert!(plan(&bad).unwrap_err().to_string().contains("unreachable"));
    for to in [0, 1, 2, 9] {
        let mut bad = spec.clone();
        bad.routes[0].to = to;
        assert!(plan(&bad).is_err());
    }
}

#[test]
fn rescue_needs_a_real_door_and_spawn_and_pays_only_on_success() {
    let mut kit = Kit::new("rescue");
    let house = Guid([42; 16]).to_string();
    let mut spec = MissionSpec {
        checkpoint: None,
        start: Start::Place(Place::at([1., 1., 5.])),
        goals: vec![
            reach("Door", 10.),
            reach("Hostage", 15.),
            reach("Exit", 20.),
        ],
        rescue: Some(Rescue {
            bank: None,
            house: house.clone(),
            profile: None,
            base: testing::CHARACTERS[0].into(),
        }),
        ..full()
    };
    spec.fail.as_mut().unwrap().signals.clear();
    let success = rehearse(&spec, Trial::default()).unwrap();
    assert!(success.reached && !success.failed, "{:?}", success.messages);
    for expected in [
        "dq_opened",
        "dq_host_spawned",
        "dq_freed",
        "dq_payout",
        "dq_host_join",
    ] {
        assert_eq!(
            success
                .messages
                .iter()
                .filter(|(_, m)| m == expected)
                .count(),
            1,
            "{expected}"
        );
    }
    for trial in [
        Trial {
            hostage_dead: true,
            ..Default::default()
        },
        Trial {
            wait: 150,
            ..Default::default()
        },
    ] {
        let failure = rehearse(&spec, trial).unwrap();
        assert!(failure.failed && !failure.reached, "{:?}", failure.messages);
        assert!(
            !failure
                .messages
                .iter()
                .any(|(_, m)| m == "dq_payout" || m == "dq_host_join")
        );
    }
    spec.repeat = Repeat::Always;
    assert!(plan(&spec).is_err());
    spec.repeat = Repeat::Once;
    assert!(kit.create(&spec).is_err());
    assert_eq!(kit.ws.head(), 0);

    let stream = kit.game.find_stream(testing::CITY).unwrap();
    let mut g = SimGroup::parse(&kit.ws.current_data(&kit.game, stream, 1).unwrap()).unwrap();
    let c = string_id("Door");
    let door = g
        .push_object(
            c,
            Guid(*b"door0000DOCTORTK"),
            crate::logic_graph::LogicSchema::gf2().layout(c).unwrap(),
        )
        .unwrap();
    let mut matrix = crate::level::IDENTITY;
    matrix[3] = [10., 0., 5., 1.];
    g.set_transform(door, matrix).unwrap();
    g.set_model(door, Some(0x3333)).unwrap();
    g.set_class_attr(door, c, 8, Some(Value::Int(0x81)))
        .unwrap();
    for (n, key) in [(11, "open"), (15, "unlock")] {
        g.set_class_attr(door, c, n, Some(Value::String(format!("dt_{house}_{key}"))))
            .unwrap();
    }
    kit.ws
        .set_resource(&kit.game, stream, 1, g.encode(), "door")
        .unwrap();
    let before = kit.ws.head();
    let made = kit.create(&spec).unwrap();
    assert!(made.warnings.iter().any(|w| w.contains("dq_host_join")));
    assert!(made.warnings.iter().any(|w| w.contains("no biography")));
    assert_eq!(kit.ws.head(), before + 1);
    assert!(
        rescue::available(&kit.ws, testing::CITY)
            .unwrap()
            .is_empty()
    );
    let report = kit.check("dq");
    assert!(report.ok(), "{:?}", report.findings);
    let mut g = SimGroup::parse(&kit.ws.current_data(&kit.game, stream, 1).unwrap()).unwrap();
    g.set_class_attr(door, c, 18, None).unwrap();
    kit.ws
        .set_resource(&kit.game, stream, 1, g.encode(), "disconnect door")
        .unwrap();
    assert!(!kit.check("dq").ok());
    kit.ws.undo().unwrap();
    kit.ws.undo().unwrap();
    assert_eq!(kit.ws.head(), before);
    assert_eq!(rescue::available(&kit.ws, testing::CITY).unwrap().len(), 1);

    let mut profile = RescueProfile {
        name: crate::npc::Text {
            text: "Eddie Marini".into(),
            ..Default::default()
        },
        biography: crate::npc::Text {
            text: "A medic in Red Hook".into(),
            ..Default::default()
        },
    };
    // A translated rescue hint must not hide a separate translation warning.
    profile
        .name
        .translations
        .insert("xx".into(), "Eddie".into());
    spec.rescue.as_mut().unwrap().profile = Some(profile.clone());
    let made = build::create_after(
        &kit.game,
        &kit.index,
        &mut kit.ws,
        &spec,
        &|_| false,
        None,
        |hint| match hint {
            rescue::Hint::Crew(rescue::CrewHint::MissingBiography) => panic!("profile supplied"),
            rescue::Hint::Crew(rescue::CrewHint::FreeSlot { .. }) => "slot".into(),
            _ => "other tip".into(),
        },
    )
    .unwrap();
    assert!(made.warnings.iter().any(|w| w == "slot"));
    assert!(made.warnings.iter().any(|w| w.contains("no texts in `xx`")));
    assert!(!made.warnings.iter().any(|w| w.contains("dq_host_join")));
    let t = &crate::text::language_tables(&kit.game, &kit.index).unwrap()[0];
    let bytes = kit
        .ws
        .current_data(&kit.game, t.stream, t.resource)
        .unwrap();
    let table = StringTable::parse(&bytes).unwrap();
    for (key, value) in [
        ("name_npc_crw_dq_host", "Eddie Marini"),
        ("name_npc_crw_dq_host_background", "A medic in Red Hook"),
    ] {
        assert_eq!(table.strings[0][table.find(string_id(key)).unwrap()], value);
    }
    kit.ws.undo().unwrap();
    assert_eq!(kit.ws.head(), before);
    profile
        .biography
        .translations
        .insert("ru".into(), " ".into());
    spec.rescue.as_mut().unwrap().profile = Some(profile);
    assert!(plan(&spec).is_err());
}

#[test]
fn bank_rescue_rehearses_open_entry_spawn_release_and_side_exit() {
    use crate::level::block::{self, BlockSpec, Facing};
    let mut recipe: BlockSpec =
        serde_json::from_str(include_str!("../../../../examples/blocks/bank.json")).unwrap();
    let spec = templates::bank_rescue(&block::generate(&recipe).unwrap(), 1).unwrap();
    assert_eq!(spec.goals[1].marker(), Some([-465.5, 6.24, 86.]));
    assert_eq!(spec.goals[2].marker(), Some([-448.5, 6.24, 86.]));
    let json = serde_json::to_string(&spec).unwrap();
    assert_eq!(MissionSpec::from_json(&json).unwrap(), spec);
    assert_eq!(spec.goals[0].marker(), Some([-460., 6.24, 81.]));
    let mut legacy = serde_json::to_value(&spec).unwrap();
    legacy["rescue"]["bank"]
        .as_object_mut()
        .unwrap()
        .remove("escort");
    legacy["goals"][0]["position"][2] = serde_json::json!(79.0);
    legacy["goals"][2]["position"][0] = serde_json::json!(-450.0);
    legacy["goals"][2]["size"] = serde_json::json!([1.6, 3., 1.6]);
    let legacy = MissionSpec::from_json(&legacy.to_string()).unwrap();
    assert!(!plan(&legacy).unwrap().objects.contains(&"HireCrewRelay"));
    assert!(
        rehearse(
            &legacy,
            Trial {
                left_behind: true,
                ..Default::default()
            }
        )
        .unwrap()
        .reached
    );
    let mut bad = spec.clone();
    if let GoalKind::Reach(place) = &mut bad.goals[2].kind {
        place.size[0] = 5.;
    }
    assert!(bad.validate().is_err());
    let mut bad = spec.clone();
    if let GoalKind::Reach(place) = &mut bad.goals[1].kind {
        place.position[0] = -460.;
    }
    assert!(bad.validate().is_err());
    let run = rehearse(&spec, Trial::default()).unwrap();
    assert!(run.reached && !run.failed, "{:?}", run.messages);
    let messages: Vec<_> = run.messages.iter().map(|(_, m)| m.as_str()).collect();
    for m in [
        "vault_request",
        "vault_host_spawned",
        "vault_freed",
        "vault_player_out",
        "vault_host_out",
        "vault_exit",
        "vault_payout",
        "vault_host_join",
    ] {
        assert_eq!(messages.iter().filter(|x| **x == m).count(), 1, "{m}");
    }
    assert!(!messages.contains(&"vault_opened"));
    for trial in [
        Trial {
            left_behind: true,
            ..Default::default()
        },
        Trial {
            hostage_dead: true,
            ..Default::default()
        },
        Trial {
            wait: 200,
            ..Default::default()
        },
    ] {
        let run = rehearse(&spec, trial).unwrap();
        assert!(run.failed && !run.reached);
        assert!(
            run.messages
                .iter()
                .all(|(_, m)| m != "vault_payout" && m != "vault_host_join")
        );
    }
    recipe.pins[0].position[2] = 140.;
    for f in [Facing::North, Facing::South, Facing::East, Facing::West] {
        recipe.pins[0].facing = f;
        let bank = templates::bank_rescue(&block::generate(&recipe).unwrap(), 1).unwrap();
        let [dx, dz] = f.direction();
        assert_eq!(
            bank.goals[1].marker(),
            Some([-460. + dz * 5.5, 6.24, 140. - dx * 5.5])
        );
        assert_eq!(
            bank.goals[2].marker(),
            Some([-460. - dz * 11.5, 6.24, 140. + dx * 11.5])
        );
    }
}
