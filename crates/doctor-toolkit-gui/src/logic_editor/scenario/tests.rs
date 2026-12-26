use super::*;
use doctor_toolkit::hash::string_id;
use doctor_toolkit::level::Location;
use doctor_toolkit::logic_graph::{GraphBuilder, LogicSchema, run::RunOptions, scope::LoadedGroup};
use doctor_toolkit::resource::simgroup::{Guid, SimGroup, Value};

fn guid(n: u8) -> Guid {
    let mut bytes = [n; 16];
    bytes[15] = 0;
    Guid(bytes)
}

fn mission(delay: f32) -> RunInput {
    let class = string_id("MultiManager");
    let mut group = SimGroup::empty();
    for (n, from, to, delay) in [(1, "start", "signal", delay), (2, "signal", "finish", 0.)] {
        let i = group
            .push_object(class, guid(n), LogicSchema::gf2().layout(class).unwrap())
            .unwrap();
        for (index, value) in [
            (0, Value::String(from.into())),
            (1, Value::Int(-1)),
            (3, Value::String(to.into())),
            (4, Value::Float(delay)),
        ] {
            group.set_class_attr(i, class, index, Some(value)).unwrap();
        }
    }
    RunInput {
        groups: vec![LoadedGroup {
            location: Location {
                stream: 0,
                resource: 1,
            },
            stream: "mission/example".into(),
            group,
        }],
        ..RunInput::default()
    }
}

#[test]
fn project_check_reopens_and_replays_commands_with_stable_actors() {
    let tmp = tempfile::tempdir().unwrap();
    let source = || Source {
        root: Some(tmp.path().to_owned()),
        scope: "mission:../example".into(),
        settings: None,
    };
    let revision = |delay| {
        Source {
            scope: source().scope,
            ..Source::default()
        }
        .capture(&mission(delay), 0, None)
    };
    let mut run = Run::new(mission(2.), RunOptions::default());
    let actions = vec![
        Action::toggle(&run, &Breakpoint::Object(0)),
        Action::Input("send:start".into()),
        Action::Advance(Until::Idle),
        Action::ToggleMessage(55),
        Action::reaction(
            &run.actors()[1],
            None,
            ManualOut {
                message: "manual".into(),
                delay: 1.0,
            },
        ),
        Action::Advance(Until::Time(12.)),
    ];
    for a in &actions {
        a.apply(&mut run).unwrap();
    }
    let script = Script {
        start: "".into(),
        seed: 2,
        lua: false,
        until: "12".into(),
        actions,
    };
    let mut original = Lab {
        source: source(),
        ..Lab::default()
    };
    original.begin(revision(2.), Some(script.clone()));
    let path = original.save(&run, "12").unwrap();
    assert_eq!(
        path.parent(),
        Some(tmp.path().join("logic-scenarios").as_path())
    );
    drop(original);
    let mut fresh = Lab {
        source: source(),
        ..Lab::default()
    };
    fresh.begin(revision(2.), None);
    fresh.open().unwrap();
    assert!(fresh.changes.is_empty());
    let saved = fresh.saved.as_ref().unwrap();
    assert_eq!(saved.script, script);
    let mut replay = Run::new(mission(2.), RunOptions::default());
    for a in &saved.script.actions {
        a.apply(&mut replay).unwrap();
    }
    assert!(!saved.journal.is_empty());
    assert_eq!(saved.journal, replay.journal());
    fresh.begin(revision(3.), None);
    assert!(
        fresh
            .changes
            .iter()
            .any(|change| change == &format!("~ mission/example#1:{}", guid(1)))
    );
    assert_eq!(fresh.changes.len(), 2);
    let mut check = fresh.saved.take().unwrap();
    check.version += 1;
    write_json(&path, &check).unwrap();
    assert!(fresh.open().is_err());
}

#[test]
fn ambiguous_and_unknown_actors_are_not_retargeted() {
    let mut run = Run::new(mission(0.), RunOptions::default());
    let wrong = Action::ToggleObject("other#1:0000".into());
    assert!(wrong.apply(&mut run).is_err());
    assert!(run.breakpoints().is_empty());
    let mut ambiguous = mission(0.);
    ambiguous.groups[0].group.objects[1].guid = guid(1);
    let mut ambiguous = Run::new(ambiguous, RunOptions::default());
    let action = Action::toggle(&run, &Breakpoint::Object(0));
    assert!(action.apply(&mut ambiguous).is_err());
}

#[test]
fn sidecar_needs_exact_bytes_and_never_changes_the_journal_format() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("trace.json");
    let context = Source::default().capture(&mission(2.), 0, None).unwrap();
    let bytes = b"[]";
    export(&path, bytes, Some(&context), None).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(linked(&path, bytes, Some(&context)), context.label());
    assert_eq!(
        linked(&path, b"[ ]", Some(&context)),
        tr("logic_check.unlinked")
    );
}

#[test]
fn lost_messages_and_inferred_senders_are_separate() {
    let input = mission(1.);
    let g = &input.groups[0];
    let mut builder = GraphBuilder::new(LogicSchema::gf2());
    builder.add_group(g.location, &g.stream, &g.group);
    let graph = builder.build(Default::default());
    let mut trace = GameTrace {
        lost: 7,
        ..GameTrace::default()
    };
    for hash in [string_id("signal"), string_id("unrelated")] {
        trace.events.push(
            serde_json::from_value(serde_json::json!({
                "seq":1,"time_ms":0,"hash":hash,"listeners":1,"receivers":[guid(2)],"origin":"game"
            }))
            .unwrap(),
        );
    }
    let mut tally = trace.events[0].clone();
    tally.count = 3;
    trace.events.push(tally);
    assert_eq!(
        Quality::count(&trace, &graph),
        Quality {
            lost: 4,
            counted: 3,
            inferred: 1,
            unknown: 1
        }
    );
}

#[cfg(unix)]
#[test]
fn scenarios_cannot_follow_a_project_link_to_an_external_directory() {
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), project.path().join("logic-scenarios")).unwrap();
    let source = Source {
        root: Some(project.path().to_owned()),
        ..Source::default()
    };
    assert!(source.path(true).is_err());
    assert!(source.path(false).is_err());
}

#[test]
fn first_delay_change_is_navigable_and_old_indices_are_not_trusted() {
    use crate::logic_editor::{LogicEditor, comparison::Report};
    let simulate = |delay| {
        let mut run = Run::new(mission(delay), RunOptions::default());
        run.schedule(0., Input::Message("start".into()));
        run.run(Until::Idle, 1000);
        run
    };
    let input = mission(5.);
    let g = &input.groups[0];
    let mut builder = GraphBuilder::new(LogicSchema::gf2());
    builder.add_group(g.location, &g.stream, &g.group);
    let mut editor = LogicEditor::new("mission:example");
    editor.graph = Some(builder.build(Default::default()));
    let old = simulate(2.);
    let new = simulate(5.);
    let report = Report::new(
        old.journal(),
        &new,
        editor.graph.as_ref(),
        String::new(),
        false,
    );
    let (selected, before, after) = report.detail().unwrap();
    assert!(before.contains("signal (+2 s)"));
    assert!(after.contains("signal (+5 s)"));
    editor.runm.set_run(new);
    editor.run_select(selected.unwrap());
    assert_eq!(
        editor.graph.as_ref().unwrap().nodes[editor.selected.unwrap()].object(),
        Some((g.location, 0))
    );

    let mut entry = old
        .journal()
        .iter()
        .find(|e| {
            matches!(
                e.what,
                doctor_toolkit::logic_graph::run::What::Deliver { .. }
            )
        })
        .unwrap()
        .clone();
    if let doctor_toolkit::logic_graph::run::What::Deliver { to, .. } = &mut entry.what {
        to.actor = Some(1);
        to.guid = Some("#1".into());
    }
    let empty = Run::new(mission(5.), RunOptions::default());
    let report = Report::new(
        &[entry],
        &empty,
        editor.graph.as_ref(),
        String::new(),
        false,
    );
    assert_eq!(report.detail().unwrap().0, None);
}
