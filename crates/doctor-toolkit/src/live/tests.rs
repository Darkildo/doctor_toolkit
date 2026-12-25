use std::time::Duration;

use super::fake::FakeGame;
use super::*;

const T: Duration = Duration::from_secs(5);

fn config(token: &str, writes: bool) -> Config {
    Config {
        port: 0,
        token: token.into(),
        writes,
        fix_input: true,
        journal: true,
        ..Default::default()
    }
}

/// A late answer is not taken for the answer to the next question (A07-05).
#[test]
fn after_a_timeout_nothing_answers_an_older_question() {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = Endpoint {
        port: listener.local_addr().unwrap().port(),
        token: String::new(),
    };
    let module = std::thread::spawn(move || {
        let mut stream = listener.accept().unwrap().0;
        let mut answered = 0;
        while let Ok((header, _)) = read_frame(&mut stream) {
            let reply = if answered == 0 {
                Response::Hello(Hello {
                    protocol: PROTOCOL_VERSION,
                    module: "slow".into(),
                    edition_ok: true,
                    edition: String::new(),
                    writes: true,
                })
            } else {
                std::thread::sleep(Duration::from_millis(400));
                Response::Peek(vec![answered])
            };
            answered += 1;
            if stream
                .write_all(&reply.to_frame_of(header.version, header.kind, header.id))
                .is_err()
            {
                break;
            }
        }
        answered
    });
    let mut c = Client::connect(&endpoint, "test", T).unwrap();
    c.set_timeout(Duration::from_millis(100));
    let e = c.lua("return 1").unwrap_err();
    assert!(matches!(&e, LinkError::Io(_)), "{e}");
    assert!(e.to_string().contains("may still have carried"), "{e}");
    // The late answer is on its way.
    std::thread::sleep(Duration::from_millis(500));
    c.set_timeout(T);
    let e = c.peek(0x1_0000, 1).unwrap_err();
    assert!(matches!(&e, LinkError::Io(_)), "{e}");
    assert!(e.to_string().contains("connect again"), "{e}");
    assert_eq!(module.join().unwrap(), 2, "the second was not sent");
}

#[test]
fn reads_through_the_client() {
    let game = FakeGame::start(config("secret", true)).unwrap();
    let mut c = Client::connect(&game.endpoint("secret"), "test", T).unwrap();
    assert!(c.hello().edition_ok);
    assert!(c.hello().writes);
    let s = c.status().unwrap();
    assert_eq!(s.state, proto::LoopState::Game);
    assert!(s.player);
    let p = c.player().unwrap().unwrap();
    assert_eq!(p.position, [283.9, -0.07, 371.8]);
    assert!(c.camera().unwrap().unwrap().fov.is_some());
    assert_eq!(c.streams().unwrap().len(), 2);
    let near = c.objects(None, 5.0, None, 10).unwrap();
    assert_eq!(near.len(), 2);
    assert!(near[0].distance <= near[1].distance);
    let switches = c
        .objects(None, 100.0, Some(proto::name_hash("VariableSwitch")), 10)
        .unwrap();
    assert_eq!(switches.len(), 1);
    assert_eq!(c.peek(0x0122_33A0, 4).unwrap().len(), 4);
    assert_eq!(c.peek(0x10, 4).unwrap_err().code(), Some(ErrorCode::Failed));
}

#[test]
fn writes_through_the_client() {
    let game = FakeGame::start(config("", true)).unwrap();
    let mut c = Client::connect(&game.endpoint(""), "test", T).unwrap();
    let done = c.teleport([1.0, 2.0, 3.0], Some(0.0)).unwrap();
    assert_eq!(done.count, 1);
    assert_eq!(c.player().unwrap().unwrap().position, [1.0, 2.0, 3.0]);
    assert_eq!(
        c.send(MessageId::Name("doctor_ping".into()), None)
            .unwrap()
            .count,
        3
    );
    assert_eq!(
        c.send(MessageId::Name("doctor_ping".into()), Some([1; 16]))
            .unwrap()
            .count,
        1
    );
    assert_eq!(game.world.lock().unwrap().sent.len(), 2);
    let l = c.lua("return GetSimTime()").unwrap();
    assert!(l.ok);
    let bad = c.lua("this is not lua").unwrap();
    assert!(!bad.ok);
}

#[test]
fn refusals_are_errors() {
    // Wrong token.
    let game = FakeGame::start(config("secret", false)).unwrap();
    let err = Client::connect(&game.endpoint("other"), "test", T)
        .err()
        .unwrap();
    assert_eq!(err.code(), Some(ErrorCode::Denied));
    // Writes switched off.
    let mut c = Client::connect(&game.endpoint("secret"), "test", T).unwrap();
    assert!(!c.hello().writes);
    let err = c.teleport([0.0; 3], None).unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Denied));
    // Another build: Hello says so, everything else is refused.
    game.world.lock().unwrap().wrong_edition = true;
    let mut c = Client::connect(&game.endpoint("secret"), "test", T).unwrap();
    assert!(!c.hello().edition_ok);
    assert_eq!(c.status().unwrap_err().code(), Some(ErrorCode::Edition));
}

#[test]
fn nobody_listening_is_unreachable() {
    let port = {
        let l = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let err = Client::connect(
        &Endpoint {
            port,
            token: String::new(),
        },
        "test",
        Duration::from_millis(500),
    )
    .err()
    .unwrap();
    assert!(matches!(err, LinkError::Unreachable(_)));
}

#[test]
fn another_protocol_version_is_refused() {
    // A server that answers every frame with version 99.
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let (h, _) = read_frame(&mut s).unwrap();
        let mut frame = Response::Status(Status {
            frame: 0,
            state: proto::LoopState::Unknown,
            player: false,
            sim_time_ms: None,
            time_of_day: None,
        })
        .to_frame(proto::kind::STATUS, h.id);
        frame[4] = 99;
        s.write_all(&frame).unwrap();
    });
    let err = Client::connect(
        &Endpoint {
            port,
            token: String::new(),
        },
        "test",
        T,
    )
    .err()
    .unwrap();
    assert_eq!(err.code(), Some(ErrorCode::Version));
}

#[test]
fn install_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = config("tok", true);
    let install = ModuleInstall::write(root, b"MZ module", &cfg).unwrap();
    assert!(installed(root));
    assert_eq!(
        std::fs::read(root.join("scripts/doctor_live.asi")).unwrap(),
        b"MZ module"
    );
    assert_eq!(Endpoint::of_game(root).token, "tok");
    // The module wrote its log.
    std::fs::write(root.join("scripts/doctor_live.log"), "loaded").unwrap();
    assert!(install.restore().unwrap());
    assert!(
        !root.join("scripts").exists(),
        "scripts/ was made by the toolkit"
    );
    assert_eq!(
        std::fs::read_to_string(root.join(LAST_LOG)).unwrap(),
        "loaded"
    );
    assert!(!installed(root));
    assert!(!restore_stale(root).unwrap());
}

#[test]
fn restore_keeps_the_players_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("scripts")).unwrap();
    std::fs::write(root.join("scripts/GF2ASI.asi"), "theirs").unwrap();
    {
        let _install = ModuleInstall::write(root, b"MZ", &config("", false)).unwrap();
        // Someone replaced the configuration meanwhile: it stays.
        std::fs::write(root.join("scripts/doctor_live.cfg"), "port=1").unwrap();
        // Dropped without restore: Drop takes the module away.
    }
    assert!(!root.join("scripts/doctor_live.asi").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("scripts/doctor_live.cfg")).unwrap(),
        "port=1"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("scripts/GF2ASI.asi")).unwrap(),
        "theirs"
    );
    // Not ours: refused.
    std::fs::write(root.join("scripts/doctor_live.asi"), "other").unwrap();
    assert!(ModuleInstall::write(root, b"MZ", &config("", false)).is_err());
}

/// A configuration (and a log) without the module is the player's: it is
/// saved for the launch and comes back, also after a crash (R03).
#[test]
fn a_configuration_of_the_player_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = root.join("scripts/doctor_live.cfg");
    let log = root.join("scripts/doctor_live.log");
    std::fs::create_dir(root.join("scripts")).unwrap();
    let theirs = || {
        (
            std::fs::read_to_string(&cfg).unwrap(),
            std::fs::read_to_string(&log).unwrap(),
        )
    };
    std::fs::write(&cfg, "port=1").unwrap();
    std::fs::write(&log, "their log").unwrap();
    let before = theirs();
    let install = ModuleInstall::write(root, b"MZ", &config("tok", false)).unwrap();
    assert_eq!(Endpoint::of_game(root).token, "tok");
    std::fs::write(&log, "our log").unwrap();
    assert!(install.restore().unwrap());
    assert_eq!(theirs(), before);
    assert_eq!(
        std::fs::read_to_string(root.join(LAST_LOG)).unwrap(),
        "our log"
    );

    // The toolkit died while the game ran; the next launch cleans up, also
    // when it stopped between two steps.
    std::mem::forget(ModuleInstall::write(root, b"MZ", &config("tok", false)).unwrap());
    assert!(restore_stale(root).unwrap());
    assert_eq!(theirs(), before);
    let state = root.join("_doctor_toolkit/live");
    std::fs::write(state.join("doctor_live.cfg.original"), "port=1").unwrap();
    restore_stale(root).unwrap();
    assert_eq!(theirs(), before);
    assert!(!restore_stale(root).unwrap(), "nothing left to do");

    // Changed while the game ran: the change stays, the earlier one is kept.
    let install = ModuleInstall::write(root, b"MZ", &config("tok", false)).unwrap();
    std::fs::write(&cfg, "port=2").unwrap();
    install.restore().unwrap();
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "port=2");
    assert_eq!(
        std::fs::read_to_string(state.join("doctor_live.cfg.kept")).unwrap(),
        "port=1"
    );
    assert!(!root.join("scripts/doctor_live.asi").exists());
}

/// One file that cannot be taken away does not keep the others, and is
/// taken away by the next try.
#[test]
fn a_file_that_stays_does_not_keep_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let asi = root.join("scripts/doctor_live.asi");
    let install = ModuleInstall::write(root, b"MZ", &config("", false)).unwrap();
    // In the place of the module something that cannot be read as a file.
    std::fs::remove_file(&asi).unwrap();
    std::fs::create_dir(&asi).unwrap();
    assert!(install.restore().is_err());
    assert!(!root.join("scripts/doctor_live.cfg").exists());
    std::fs::remove_dir(&asi).unwrap();
    std::fs::write(&asi, b"MZ").unwrap();
    assert!(restore_stale(root).unwrap());
    assert!(!root.join("scripts").exists());
}

/// An installation of 1.4.1 left by a crash is taken away as before.
#[test]
fn an_installation_of_an_older_version_is_taken_away() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let state = root.join("_doctor_toolkit/live");
    for d in [root.join("scripts"), state.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    for (name, data) in [("doctor_live.asi", "MZ"), ("doctor_live.cfg", "port=5")] {
        std::fs::write(root.join("scripts").join(name), data).unwrap();
        std::fs::write(state.join(format!("{name}.written")), data).unwrap();
    }
    std::fs::write(state.join("scripts.made"), "").unwrap();
    assert!(restore_stale(root).unwrap());
    assert!(!root.join("scripts").exists());
}

#[test]
fn stale_install_is_taken_away() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let install = ModuleInstall::write(root, b"MZ", &config("", false)).unwrap();
    std::mem::forget(install); // the toolkit died while the game ran
    assert!(installed(root));
    assert!(restore_stale(root).unwrap());
    assert!(!root.join("scripts").exists());
}

#[test]
fn finds_the_loader() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(loader::find(root), None);
    std::fs::write(root.join("winmm.dll"), "a system DLL").unwrap();
    assert_eq!(loader::find(root), None);
    std::fs::write(root.join("DINPUT8.dll"), b"xx Ultimate ASI Loader xx").unwrap();
    std::fs::create_dir(root.join("scripts")).unwrap();
    std::fs::write(root.join("scripts/GF2ASI.asi"), "").unwrap();
    let l = loader::find(root).unwrap();
    assert!(l.ultimate);
    assert_eq!(l.modules, ["scripts/GF2ASI.asi"]);
    assert_eq!(l.wine_override(), "dinput8=n,b");
}

#[test]
fn tokens_differ() {
    assert_ne!(new_token(), new_token());
    assert_eq!(new_token().len(), 32);
}

#[test]
fn a_start_in_a_level_installs_the_module_for_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Without any loader nothing is written: the module could not load.
    if !loader::available(root) {
        assert!(matches!(
            install_for_input(root).unwrap(),
            InputFix::Missing(_)
        ));
        assert!(!root.join("scripts").exists());
    }
    std::fs::write(root.join("dinput8.dll"), b"xx Ultimate ASI Loader xx").unwrap();
    match install_for_input(root).unwrap() {
        InputFix::Installed(install) => {
            // Only the input fix: no teleport, messages or Lua.
            assert!(!install.config().writes);
            assert!(install.config().fix_input);
            let text = std::fs::read_to_string(root.join("scripts/doctor_live.cfg")).unwrap();
            assert!(text.contains("fix_input=1") && text.contains("writes=0"));
            assert!(install.restore().unwrap());
            assert!(!root.join("scripts").exists());
        }
        // The module is not built on this machine.
        InputFix::Missing(why) => {
            assert_eq!(why, InputObstacle::NoModule);
            assert!(module_binary().is_none());
        }
    }
}

#[test]
fn the_journal_through_the_client() {
    use proto::journal::{EventBody, OutputSource, mask};
    let game = FakeGame::start(config("", true)).unwrap();
    let mut c = Client::connect(&game.endpoint(""), "test", T).unwrap();
    assert_eq!(c.version(), proto::PROTOCOL_VERSION);
    assert!(c.has_journal());
    let first = c.events(0, mask::ALL, 100).unwrap();
    assert!(first.events.is_empty());
    assert_eq!(first.recording, mask::ALL_V3);
    c.lua("print(\"hello\")").unwrap();
    assert!(!c.lua("this is bad").unwrap().ok);
    c.send(MessageId::Name("doctor_ping".into()), None).unwrap();
    let b = c.events(first.next - 1, mask::ALL, 100).unwrap();
    assert_eq!(b.events.len(), 3, "{b:?}");
    assert!(matches!(
        &b.events[0].body,
        EventBody::Output { source: OutputSource::Print, text, .. } if text == "hello"
    ));
    assert!(matches!(
        &b.events[1].body,
        EventBody::LuaError { status: 3, .. }
    ));
    let EventBody::Message {
        receivers,
        listeners,
        ..
    } = &b.events[2].body
    else {
        panic!("not a message: {:?}", b.events[2]);
    };
    // Two with a position and the logic object.
    assert_eq!(*listeners, 3);
    assert!(receivers.contains(&[4; 16]));
    // Only errors; nothing new after the last one.
    let errors = c.events(0, mask::LUA_ERROR, 100).unwrap();
    assert_eq!(errors.events.len(), 1);
    assert!(
        c.events(b.next - 1, mask::ALL, 100)
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn every_object_through_the_client() {
    let game = FakeGame::start(config("", false)).unwrap();
    let mut c = Client::connect(&game.endpoint(""), "test", T).unwrap();
    let all = c.world(proto::WorldFilter::default(), 100).unwrap();
    assert_eq!(all.total, 5);
    assert_eq!(all.objects.len(), 5);
    assert_eq!(all.stream_name(1), Some("gf2\\cuba.str"));
    let logic = c
        .world(
            proto::WorldFilter {
                positioned: Some(false),
                ..Default::default()
            },
            100,
        )
        .unwrap();
    assert_eq!(logic.objects.len(), 2);
    assert!(logic.objects.iter().all(|o| o.position.is_none()));
    assert_eq!(
        logic.class_name(logic.objects[0].class),
        Some("VariableSwitch")
    );
    let one = c
        .world(
            proto::WorldFilter {
                guids: vec![[5; 16]],
                ..Default::default()
            },
            100,
        )
        .unwrap();
    assert_eq!(one.objects.len(), 1);
    assert!(!one.objects[0].listening);
    // `max` cuts the list, `total` still counts.
    let cut = c.world(proto::WorldFilter::default(), 2).unwrap();
    assert_eq!((cut.total, cut.objects.len()), (5, 2));
}

#[test]
fn a_module_of_protocol_1_still_answers() {
    let game = FakeGame::start(config("t", false)).unwrap();
    game.world.lock().unwrap().protocol = 1;
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert_eq!(c.version(), 1);
    assert!(!c.has_journal());
    assert!(c.status().unwrap().player);
    let err = c.events(0, proto::journal::mask::ALL, 10).unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Unsupported));
}

#[test]
fn a_frame_of_version_1_cannot_carry_a_request_of_version_2() {
    let game = FakeGame::start(config("t", false)).unwrap();
    let mut s = std::net::TcpStream::connect(("127.0.0.1", game.port)).unwrap();
    s.write_all(
        &Request::Hello {
            token: "t".into(),
            client: "old".into(),
        }
        .to_frame_of(1, 1),
    )
    .unwrap();
    let (h, _) = read_frame(&mut s).unwrap();
    // A client of stage 34 gets its answers in version 1.
    assert_eq!(h.version, 1);
    s.write_all(
        &Request::Events {
            after: 0,
            kinds: 1,
            max: 1,
        }
        .to_frame_of(1, 2),
    )
    .unwrap();
    let (h, payload) = read_frame(&mut s).unwrap();
    assert_eq!(h.version, 1);
    let Response::Error(f) = Response::decode(h.kind, &payload).unwrap() else {
        panic!("not an error");
    };
    assert_eq!(f.code, ErrorCode::Unsupported);
}

#[test]
fn breakpoints_pause_and_step_through_the_client() {
    use proto::{BreakOn, BreakRule, Control, StopPlace, StopReason};
    let game = FakeGame::start(config("", true)).unwrap();
    let mut c = Client::connect(&game.endpoint(""), "test", T).unwrap();
    assert!(c.has_debug());
    let d = c.debug_state().unwrap();
    assert!(d.stop.is_none() && d.rules.is_empty());
    // A break on a message to one object.
    let ping = proto::name_hash("doctor_ping");
    c.set_breaks(vec![BreakRule::message(ping, Some([4; 16]))], 30)
        .unwrap();
    assert_eq!(c.debug_state().unwrap().hold_limit_s, 30);
    // The game's own traffic hits it in the bus: the game stands there.
    game.world.lock().unwrap().activity(0);
    let d = c.debug_state().unwrap();
    let stop = d.stop.unwrap();
    assert_eq!(stop.place, StopPlace::Bus);
    let StopReason::Message {
        hash, receivers, ..
    } = &stop.reason
    else {
        panic!("{stop:?}");
    };
    assert_eq!(*hash, ping);
    assert!(receivers.contains(&[4; 16]));
    assert_eq!(d.hits, 1);
    // Standing: the frame does not move, writes inside the game's code are
    // refused, reads answer.
    let frame = c.status().unwrap().frame;
    assert_eq!(c.status().unwrap().frame, frame);
    assert_eq!(
        c.teleport([0.0; 3], None).unwrap_err().code(),
        Some(ErrorCode::NotReady)
    );
    assert!(c.player().unwrap().is_some());
    c.control(Control::Continue).unwrap();
    assert!(c.debug_state().unwrap().stop.is_none());
    assert!(c.status().unwrap().frame > frame);
    // Pause and step stand in a frame, where writes run.
    c.control(Control::Pause).unwrap();
    let d = c.debug_state().unwrap();
    assert_eq!(d.stop.as_ref().unwrap().place, StopPlace::Frame);
    assert_eq!(c.teleport([1.0, 0.0, 1.0], None).unwrap().count, 1);
    let before = c.status().unwrap().frame;
    c.control(Control::Step).unwrap();
    let d = c.debug_state().unwrap();
    assert_eq!(d.stop.unwrap().reason, StopReason::Step);
    assert_eq!(c.status().unwrap().frame, before + 1);
    c.control(Control::Continue).unwrap();
    // A message the link sends stops in the next frame; a one-shot rule
    // goes away after its hit.
    c.set_breaks(
        vec![BreakRule {
            on: BreakOn::Message {
                hash: ping,
                receiver: None,
            },
            once: true,
        }],
        0,
    )
    .unwrap();
    c.send(MessageId::Name("doctor_ping".into()), None).unwrap();
    let d = c.debug_state().unwrap();
    assert_eq!(d.stop.unwrap().place, StopPlace::Frame);
    assert!(d.rules.is_empty());
    c.control(Control::Continue).unwrap();
    // A traced node of a visual script, and Lua errors.
    c.set_breaks(
        vec![
            BreakRule {
                on: BreakOn::Output {
                    text: "dt:doctor_demo:3;".into(),
                },
                once: false,
            },
            BreakRule {
                on: BreakOn::LuaError,
                once: false,
            },
        ],
        0,
    )
    .unwrap();
    game.world.lock().unwrap().activity(0);
    assert!(c.debug_state().unwrap().stop.is_none(), "node 2 printed");
    game.world.lock().unwrap().activity(1);
    let stop = c.debug_state().unwrap().stop.unwrap();
    assert_eq!(stop.place, StopPlace::Print);
    c.control(Control::Continue).unwrap();
    assert!(!c.lua("this is bad").unwrap().ok);
    assert!(matches!(
        c.debug_state().unwrap().stop.unwrap().reason,
        StopReason::LuaError { .. }
    ));
    c.control(Control::Continue).unwrap();
    c.set_breaks(Vec::new(), 0).unwrap();
    assert!(c.debug_state().unwrap().rules.is_empty());
}

#[test]
fn free_camera_and_texture_through_the_client() {
    let game = FakeGame::start(config("", true)).unwrap();
    let mut c = Client::connect(&game.endpoint(""), "test", T).unwrap();
    let mut view = c.camera().unwrap().unwrap();
    view.pose.position = [10.0, 20.0, 30.0];
    c.set_camera(Some(view)).unwrap();
    assert_eq!(
        c.camera().unwrap().unwrap().pose.position,
        [10.0, 20.0, 30.0]
    );
    assert_eq!(c.debug_state().unwrap().camera, Some(view));
    c.set_camera(None).unwrap();
    assert_ne!(
        c.camera().unwrap().unwrap().pose.position,
        [10.0, 20.0, 30.0]
    );
    let name = proto::name_hash(super::fake::FAKE_TEXTURE);
    assert_eq!(c.texture(name, vec![0; 84]).unwrap().count, 1);
    assert_eq!(
        c.texture(name, vec![0; 10]).unwrap_err().code(),
        Some(ErrorCode::Failed)
    );
    assert_eq!(
        c.texture(7, vec![0; 84]).unwrap_err().code(),
        Some(ErrorCode::Failed)
    );
    assert_eq!(game.world.lock().unwrap().replaced, [(name, 84)]);
    // Writes need writes=1; breakpoints are not writes.
    let ro = FakeGame::start(config("", false)).unwrap();
    let mut r = Client::connect(&ro.endpoint(""), "test", T).unwrap();
    assert_eq!(
        r.set_camera(None).unwrap_err().code(),
        Some(ErrorCode::Denied)
    );
    assert!(r.set_breaks(Vec::new(), 0).is_ok());
}

#[test]
fn counts_of_messages_go_to_new_clients_only() {
    use proto::journal::{EventBody, mask};
    let game = FakeGame::start(config("", true)).unwrap();
    game.world.lock().unwrap().activity(0);
    let mut c = Client::connect(&game.endpoint(""), "test", T).unwrap();
    let b = c.events(0, mask::ALL_V3, 100).unwrap();
    assert!(
        b.events
            .iter()
            .any(|e| matches!(e.body, EventBody::MessageCounts { .. }))
    );
    // A client of protocol 2 asks with every bit and still gets only what
    // it can read.
    let mut s = std::net::TcpStream::connect(("127.0.0.1", game.port)).unwrap();
    s.write_all(
        &Request::Hello {
            token: String::new(),
            client: "old".into(),
        }
        .to_frame_of(2, 1),
    )
    .unwrap();
    read_frame(&mut s).unwrap();
    s.write_all(
        &Request::Events {
            after: 0,
            kinds: 0xFF,
            max: 100,
        }
        .to_frame_of(2, 2),
    )
    .unwrap();
    let (h, payload) = read_frame(&mut s).unwrap();
    assert_eq!(h.version, 2);
    let Response::Events(b) = Response::decode(h.kind, &payload).unwrap() else {
        panic!("not events");
    };
    assert!(
        !b.events
            .iter()
            .any(|e| matches!(e.body, EventBody::MessageCounts { .. }))
    );
    assert_eq!(b.recording, mask::ALL);
}

#[test]
fn a_module_of_protocol_2_still_answers() {
    let game = FakeGame::start(config("t", true)).unwrap();
    game.world.lock().unwrap().protocol = 2;
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert_eq!(c.version(), 2);
    assert!(c.has_journal() && !c.has_debug());
    assert!(c.events(0, proto::journal::mask::ALL, 10).is_ok());
    assert_eq!(
        c.debug_state().unwrap_err().code(),
        Some(ErrorCode::Unsupported)
    );
}

#[test]
fn world_and_state_of_protocol_4() {
    use proto::{MoneyChange, StreamAction, TimeChange};
    let game = FakeGame::start(config("t", true)).unwrap();
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert!(c.version() >= 4);
    assert!(c.has_state());

    // The clock: time and rate, then back to the level's rate.
    let t = c.time_of_day().unwrap().unwrap();
    assert_eq!((t.hour, t.minute, t.rate), (12, 0, 60.0));
    c.set_time(TimeChange {
        time: Some([23, 30, 0]),
        rate: Some(0.0),
    })
    .unwrap();
    let t = c.time_of_day().unwrap().unwrap();
    assert_eq!((t.hour, t.minute, t.rate), (23, 30, 0.0));
    assert_eq!(c.status().unwrap().time_of_day, Some([23, 30, 0]));
    c.set_time(TimeChange {
        time: None,
        rate: Some(-1.0),
    })
    .unwrap();
    assert_eq!(c.time_of_day().unwrap().unwrap().rate, 60.0);
    assert!(c.weather().unwrap().rain.is_none());

    // Money: add, set, never below zero.
    c.set_money(MoneyChange::Add(12_345.0)).unwrap();
    assert_eq!(c.money().unwrap().unwrap().cash, 12_345.0);
    c.set_money(MoneyChange::Set(500.0)).unwrap();
    assert_eq!(c.money().unwrap().unwrap().cash, 500.0);
    assert_eq!(game.world.lock().unwrap().money.cash, 500.0);

    // Family and mission.
    let f = c.family().unwrap();
    assert_eq!(f.crew.len(), 7);
    assert!(f.crew[0].taken());
    assert_eq!(
        proto::state::specialty_names(f.crew[0].specialties),
        ["medic"]
    );
    assert_eq!(f.families[0].hash, proto::addr::PLAYER_FAMILY);
    let m = c.mission().unwrap();
    assert!(m.current.is_none());
    assert_eq!(m.checkpoints[0].number, 737);

    // Variables by name: read, set, unknown.
    let h = proto::name_hash(fake::FAKE_VARIABLE);
    assert_eq!(c.variables(vec![h]).unwrap()[0].value, 0);
    c.set_variable(h, 7).unwrap();
    assert_eq!(c.variables(vec![h]).unwrap()[0].value, 7);
    assert_eq!(c.variables(Vec::new()).unwrap().len(), 1);
    assert_eq!(
        c.set_variable(proto::name_hash("no_such"), 1)
            .unwrap_err()
            .code(),
        Some(ErrorCode::Failed)
    );

    // Streams one at a time: a second request waits for the first.
    c.stream_load("gf2/cuba/local/yuri/high/filler_056_01.str")
        .unwrap();
    assert_eq!(
        c.stream_load("gf2/cuba/local/yuri/high/filler_056_02")
            .unwrap_err()
            .code(),
        Some(ErrorCode::NotReady)
    );
    let q = c.stream_queue().unwrap();
    assert_eq!(
        q.requests[0].name,
        "gf2\\cuba\\local\\yuri\\high\\filler_056_01"
    );
    assert!(!q.requests[0].done);
    let q = c.stream_queue().unwrap();
    assert!(q.requests[0].done);
    assert!(
        c.streams()
            .unwrap()
            .iter()
            .any(|s| s.name.ends_with("filler_056_01"))
    );
    // The link unloads what it loaded; a stream of the game only by force.
    assert_eq!(
        c.stream_unload("gf2/cuba", false).unwrap_err().code(),
        Some(ErrorCode::Denied)
    );
    c.stream_unload("gf2/cuba/local/yuri/high/filler_056_01", false)
        .unwrap();
    let q = c.stream_queue().unwrap();
    assert_eq!(q.requests[1].action, StreamAction::Unload);
    c.stream_queue().unwrap();
    assert!(
        !c.streams()
            .unwrap()
            .iter()
            .any(|s| s.name.ends_with("filler_056_01"))
    );
}

#[test]
fn state_writes_need_permission_and_a_new_module() {
    let game = FakeGame::start(config("t", false)).unwrap();
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert!(c.time_of_day().unwrap().is_some());
    assert_eq!(
        c.set_money(proto::MoneyChange::Add(1.0))
            .unwrap_err()
            .code(),
        Some(ErrorCode::Denied)
    );
    assert_eq!(
        c.stream_load("gf2/cuba/x").unwrap_err().code(),
        Some(ErrorCode::Denied)
    );
    // A module of stage 35 speaks protocol 3: the client goes down to it
    // and does without the world and the state.
    game.world.lock().unwrap().protocol = 3;
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert_eq!(c.version(), 3);
    assert!(c.has_debug() && !c.has_state());
    assert!(matches!(
        c.time_of_day().unwrap_err(),
        LinkError::Unexpected(_) | LinkError::Refused(_)
    ));
}

/// Protocol 5 (stage 46): the files the module redirects, from its
/// configuration; a module of protocol 4 is asked with version 4 and has
/// none.
#[test]
fn redirected_files_of_protocol_5() {
    use proto::files::Redirect;
    let mut cfg = config("t", false);
    cfg.redirects = vec![Redirect {
        from: "cmd.txt".into(),
        to: "Z:\\o\\cmd.txt".into(),
    }];
    let game = FakeGame::start(cfg).unwrap();
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert_eq!(c.version(), proto::PROTOCOL_VERSION);
    assert!(c.has_files());
    let f = c.files().unwrap();
    assert!(f.hooked);
    assert_eq!(f.total, 1);
    assert_eq!(f.used(), 1);
    assert_eq!(f.redirects[0].from, "cmd.txt");
    // Read-only: allowed with writes off.
    assert!(!proto::Request::Files.writes());

    game.world.lock().unwrap().protocol = 4;
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert_eq!(c.version(), 4);
    assert!(!c.has_files());
    assert_eq!(c.files().unwrap_err().code(), Some(ErrorCode::Unsupported));
}

#[test]
fn opened_redirects_are_counted_from_the_module_log() {
    let log = "[frame 0] files: 2 redirect(s) from Z:\\g, 13 calls hooked: on\n\
        [frame 0] files: CreateFileW from 0x00acf5c8 cmd.txt -> Z:\\o\\cmd.txt\n\
        [frame 3] files: CreateFileW from 0x00acf5c8 gf2/cuba.str (Z:\\g/gf2\\cuba.str)\n\
        [frame 9] files: CreateFileW from 0x00acf5c8 gf2/cuba.toc -> Z:\\o\\cuba.toc\n";
    assert_eq!(redirected_in_log(log), 2);
    assert_eq!(redirected_in_log(""), 0);
    // Stage 100: streams composed from resource patches, and those that
    // could not be.
    let log = "[frame 0] resources: 2 stream(s) composed from a resource patch; the file device's seek hooked: on\n\
        [frame 2] resources: gf2/cuba.str composed in 310 us: 7 resources of the game (15 blocks, 1 reads), 1 replaced, 0 added; 131072 -> 131072 bytes in 5 pieces, data size 100269\n\
        [frame 2] resources: gf2/cuba/local.str is not composed, the game reads its own file: the patch was made for a stream of 1 bytes, the game's has 9043968\n";
    assert_eq!(composed_in_log(log), (1, 1));
    assert_eq!(composed_in_log(""), (0, 0));
}

/// Protocol 6 (stage 47): an object moved, turned, hidden and its logic
/// stopped in the fake game, the journal of the link and undo; refusals
/// for logic without a matrix, writes off and an older module.
#[test]
fn objects_edited_through_the_client_of_protocol_6() {
    use proto::edit::{EditKind, EditValue, moved, rotate_y, with_position};
    let game = FakeGame::start(config("t", true)).unwrap();
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert_eq!(c.version(), proto::PROTOCOL_VERSION);
    assert!(c.has_edits());
    let g = [3u8; 16];
    let s = c.object(g).unwrap();
    assert!(s.supported() && s.shown() == Some(true) && s.listening);
    let m = s.matrix.unwrap();
    let e = c
        .object_transform(g, with_position(&m, [301.0, 0.0, 400.0]))
        .unwrap();
    assert_eq!(e.kind, EditKind::Transform);
    assert_eq!(e.before, EditValue::Matrix(m));
    // The object list follows.
    let near = c.objects(Some([301.0, 0.0, 400.0]), 0.5, None, 5).unwrap();
    assert_eq!(near[0].guid, g);
    let turned = rotate_y(&c.object(g).unwrap().matrix.unwrap(), 1.0);
    c.object_transform(g, turned).unwrap();
    c.object_enable(g, false, false).unwrap();
    let s = c.object(g).unwrap();
    assert!(s.hidden_by_link && s.shown() == Some(false));
    // Hiding twice, or showing what the link did not hide, is refused.
    assert_eq!(
        c.object_enable(g, false, false).unwrap_err().code(),
        Some(ErrorCode::BadRequest)
    );
    assert_eq!(
        c.object_enable([1; 16], true, false).unwrap_err().code(),
        Some(ErrorCode::BadRequest)
    );
    // Logic without a matrix: its listener only.
    c.object_enable([4; 16], false, true).unwrap();
    assert!(!c.object([4; 16]).unwrap().listening);
    assert_eq!(
        c.object_transform([4; 16], m).unwrap_err().code(),
        Some(ErrorCode::Failed)
    );
    assert_eq!(c.object_edits().unwrap().len(), 4);
    assert_eq!(moved(&c.object_edits().unwrap()), vec![(g, turned)]);
    // Undo of one object goes past the edits of others.
    let u = c.object_undo(Some(g)).unwrap();
    assert_eq!((u.kind, u.after), (EditKind::Shown, EditValue::Flag(true)));
    assert!(c.object(g).unwrap().shown() == Some(true));
    c.object_undo(Some(g)).unwrap();
    c.object_undo(Some(g)).unwrap();
    assert_eq!(c.object(g).unwrap().matrix, Some(m));
    assert_eq!(
        c.object_undo(Some(g)).unwrap_err().code(),
        Some(ErrorCode::BadRequest)
    );
    assert_eq!(c.object_forget(None).unwrap().count, 1);
    assert!(c.object_edits().unwrap().is_empty());
    assert_eq!(
        c.object([9; 16]).unwrap_err().code(),
        Some(ErrorCode::Failed)
    );

    // Writes off: reads still answer.
    let ro = FakeGame::start(config("t", false)).unwrap();
    let mut c = Client::connect(&ro.endpoint("t"), "test", T).unwrap();
    assert!(c.object(g).is_ok());
    assert_eq!(
        c.object_transform(g, m).unwrap_err().code(),
        Some(ErrorCode::Denied)
    );
    // A module of stage 46 speaks protocol 5.
    game.world.lock().unwrap().protocol = 5;
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert!(!c.has_edits());
    assert_eq!(
        c.object(g).unwrap_err().code(),
        Some(ErrorCode::Unsupported)
    );
}

/// Protocol 7 (stage 58): the profile of the fake game — rings, reads,
/// textures, memory and the sampler on request, reset, the rates between
/// two profiles, text and JSON; read-only with writes off; a module of
/// protocol 6 is asked with version 6 and has none.
#[test]
fn profile_of_protocol_7() {
    let game = FakeGame::start(config("t", false)).unwrap();
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert!(c.has_profile());
    let a = c.profile(false, false, 0).unwrap();
    assert!(a.present_hooked && a.reads_hooked);
    assert!(a.memory.is_none() && a.samples.is_empty());
    assert!(!a.pass_us.is_empty());
    let fps = a.main_fps().unwrap();
    assert!((20.0..35.0).contains(&fps), "{fps}");
    let t = a.textures.as_ref().unwrap();
    assert_eq!(
        (t.taken, t.created, t.render_targets, t.cubes),
        (5, 4, 2, 1)
    );
    assert_eq!(a.role(a.main_thread), Some("main"));
    // Memory and the sampler when asked; the sampler is capped at 10 s.
    let b = c.profile(true, true, 20_000).unwrap();
    assert!(b.memory.unwrap().finished);
    assert_eq!(b.samples.len(), 2);
    assert_eq!(b.samples[0].samples, proto::profile::MAX_SAMPLE_MS);
    assert!(b.samples[0].in_image() > 0);
    assert!(b.frame_rate(&a).is_some() && b.sim_rate(&a).is_some());
    // After the reset the rings start again.
    let after = c.profile(false, false, 0).unwrap();
    assert!(after.pass_us.len() < b.pass_us.len());
    assert!(after.reset_at_us > 0);
    assert_eq!(after.passes, b.passes + 1);
    let text = profile::to_text(&b);
    for part in [
        "main loop:",
        "presents:",
        "reads by thread:",
        "(main)",
        "textures: 5/4096",
        "memory:",
        "clock:",
        "sampler, thread",
        "in godfather2.exe",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    let json = profile::to_json(&b, true);
    assert_eq!(json["samples"][0]["role"], "main");
    assert_eq!(
        json["pass"]["us"].as_array().unwrap().len(),
        b.pass_us.len()
    );
    assert!(json["pass"]["stats"]["p99_ms"].is_number());
    assert!(profile::to_json(&b, false)["pass"].get("us").is_none());

    game.world.lock().unwrap().protocol = 6;
    let mut c = Client::connect(&game.endpoint("t"), "test", T).unwrap();
    assert!(!c.has_profile());
    assert_eq!(
        c.profile(false, false, 0).unwrap_err().code(),
        Some(ErrorCode::Unsupported)
    );
}

/// The toolkit's loader stands in the game for one launch: with a record,
/// so that it goes after a crash of the toolkit too, and never in the place
/// of another one.
#[test]
fn the_loader_of_a_launch_goes_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let (root, binary) = (dir.path().join("game"), dir.path().join("loader.dll"));
    let target = root.join("dinput8.dll");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(&binary, b"MZ toolkit").unwrap();
    assert!(!loader::restore_stale(&root).unwrap());

    loader::put(&root, &binary).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"MZ toolkit");
    assert!(loader::find(&root).is_some(), "the module will be loaded");
    assert!(restore_stale(&root).unwrap());
    assert!(!target.exists());
    assert!(!restore_stale(&root).unwrap(), "once");

    // Someone put a loader of his own there while the game ran.
    loader::put(&root, &binary).unwrap();
    std::fs::write(&target, b"MZ Ultimate ASI Loader").unwrap();
    assert!(!restore_stale(&root).unwrap());
    assert_eq!(std::fs::read(&target).unwrap(), b"MZ Ultimate ASI Loader");
    // And a game with a loader is offered none.
    assert_eq!(loader::offered(&root), None);
    assert!(!loader::install_for_launch(&root).unwrap());
}

/// An executable the module does not know is told of before the launch.
#[test]
fn a_start_in_a_level_of_another_edition_is_told_of() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("dinput8.dll"), b"xx Ultimate ASI Loader xx").unwrap();
    let module = module_binary().is_some();
    let expected = |why| {
        if module {
            why
        } else {
            Some(InputObstacle::NoModule)
        }
    };
    assert_eq!(input_obstacle(root), expected(None));
    std::fs::write(root.join("godfather2.exe"), b"MZ another").unwrap();
    assert_eq!(input_obstacle(root), expected(Some(InputObstacle::Edition)));
}
