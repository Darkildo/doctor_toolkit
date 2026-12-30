use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use super::*;
use crate::crash::{
    self, Report,
    delivery::{game_event, loading_evidence, loading_evidence_with_history, report_key},
};

const TEXT: &str = r"doctor_crash 1.9.0 on PC 1.0.789.0 (build of 2009-10-05)
time: 2026-03-12 03:10:03 UTC (local)

[exception]
code: 0xC0000005 ACCESS_VIOLATION (read of 0x0000000c)
address: 0x0042138b godfather2.exe+0x0002138b
known: private-player

[registers]
memory at edx 19b30db0: 00000000 00000000 00000000 C8420100 00000000 00000000 00000000 075ADA12 075ADA12 075ADA12 075ADA12 00000000

[stack]
esp+0x000c 0x004215d7 godfather2.exe+0x000215d7 in [resource-loader] private-player
esp+0x000d 0x00000123 addon.asi+0x00000123
esp+0x000e 0x00000123 C:\private-player\secret.asi+0x00000123

[game]
cmd.txt: -private-player -stream gf2 queens
arguments: --key=private-player
main loop: level (GameMainLoop)

[lua errors]
private-player

[messages]
-0.001 s  #6  0xc2010fb7 iMsgStreamBeginLoad  data 0x0389a848  thread 0x24  from 0x00402f78 x
-0.002 s  #5  0xabcdefab private-player
# Each message once
-0.001 s  #6  0xc2010fb7

[streams]
making objects of: gf2\globals_global.str
waiting: state 1  id 0x00000001  gf2\globals_global.str
waiting: state 0  id 0x00000002  gf2\queens_global.str
waiting: state 0  id 0x00000003  gf2\queens.str
loaded: gf2/../private-player.str
loaded: C:\private-player.str

[mods]
launch: mode=point laa=true live=false
mod: addon_mod | 1 | private-player
mod: C:\private-player | 2 | something

[modules]
0x00112000-0x00122000 addon.asi
0x00122000-0x00123000 doctor_live.asi
0x00123000-0x00124000 C:\private-player\secret.asi

[minidump]
C:\private-player\secret.dmp";

fn example() -> CrashEvent {
    game::event(&Report::parse(TEXT).unwrap(), true).unwrap()
}

fn setup() -> (tempfile::TempDir, Queue) {
    let dir = tempfile::tempdir().unwrap();
    let queue = Queue {
        dir: dir.path().join("delivery"),
        destination: Some("https://example.invalid/v1/crashes".into()),
    };
    (dir, queue)
}

fn grant_before_example(q: &Queue) {
    q.set_automatic(true).unwrap();
    q.with_state(true, |s| {
        s.automatic_after = Some("2025-01-01T00:00:00Z".into());
        Ok(())
    })
    .unwrap()
}

/// The sections about scripts, receivers and waiting messages are for the
/// player and the author of the mod: what is sent does not know them.
#[test]
fn the_sections_about_scripts_and_receivers_are_not_sent() {
    let more = TEXT.replace(
        "[lua errors]",
        "[stack start]\nesp+0x0ff0 0x00401000 godfather2.exe+0x00001000\n\n\
         [lua stack]\nscripts: 1 call(s) under way, run by the thread that crashed\n  \
         1  secret_mod.lua:3 in the function from line 1, called as OnEnter\n\n[lua errors]",
    );
    let more = more.replace(
        "[streams]",
        "[direct messages]\n-0.001 s  #6  0x12345678  to TriggerBox \
         53cdb758d1dee3c1444f43544f52544b  data 0x00000000  thread 0x24  from 0x00408c1a\n\n\
         [pending messages]\nwaiting: 1, places in the queue: 1024\n\
         +6.799 s  0x23456789  to everyone  data 0x00000000\n\n[streams]",
    );
    let old = Report::parse(TEXT).unwrap();
    let new = Report::parse(&more).unwrap();
    assert_eq!(new.section("lua stack").len(), 2);
    assert_eq!(new.section("pending messages").len(), 2);
    assert_eq!(old.summary(), new.summary());
    for names in [false, true] {
        let json = |r| {
            let mut e = serde_json::to_value(game::event(r, names).unwrap()).unwrap();
            e["event_id"] = serde_json::Value::Null;
            e
        };
        assert_eq!(json(&old), json(&new));
    }
}

#[test]
fn report_parsing_preserves_evidence_but_never_forwards_free_text() {
    let (dir, _) = setup();
    let reports = crash::dir(dir.path());
    std::fs::create_dir_all(&reports).unwrap();
    let path = reports.join("crash-20260312-031003.txt");
    std::fs::write(&path, TEXT).unwrap();
    std::fs::write(path.with_extension("dmp"), "private-player").unwrap();
    let report = crash::last(dir.path()).unwrap();
    let key = report_key(&path).unwrap();
    assert_eq!(report_key(&report.path).unwrap(), key);
    let summary = game_event(&report, false).unwrap();
    assert_eq!(summary.game_build, "1.0.789.0");
    assert_eq!(summary.toolkit_version, "1.9.0");
    assert_eq!(summary.timestamp, "2026-03-12T03:10:03Z");
    assert_eq!(summary.code, "0xc0000005");
    assert_eq!(summary.offset, 0x2138b);
    assert_eq!(summary.resource_id, Some(0x12da5a07));
    assert_eq!(
        summary.streams,
        ["gf2/globals_global", "gf2/queens_global", "gf2/queens"]
    );
    assert_eq!(summary.messages, ["iMsgStreamBeginLoad", "0xabcdefab"]);
    assert_eq!(summary.frames[0].offset, 0x215d7);
    assert_eq!(summary.mode, "point");
    assert_eq!(summary.live, Some(false));
    assert_eq!(summary.laa, Some(true));
    let json = serde_json::to_string(&summary).unwrap();
    for forbidden in [
        "private-player",
        "addon",
        "19b30db0",
        "memory",
        "arguments",
        ".dmp",
        &key,
    ] {
        assert!(!json.contains(forbidden), "{forbidden}");
    }
    let named = game_event(&report, true).unwrap();
    assert_ne!(summary.event_id, named.event_id);
    assert_eq!(named.plugins, ["addon.asi"]);
    assert_eq!(named.mods, ["addon_mod"]);
    assert_eq!(named.frames[1].module, "addon.asi");
    assert!(
        !serde_json::to_string(&named)
            .unwrap()
            .contains("private-player")
    );

    let changed = TEXT
        .replace("C8420100", "00000000")
        .replace("launch:", "ignored:");
    let older = game::event(&Report::parse(&changed).unwrap(), false).unwrap();
    assert_eq!(older.resource_id, None);
    assert_eq!(older.mode, "level");
    assert_eq!(older.live, None);
    let external = TEXT.replace("mode=point", "mode=unknown");
    let summary = game::event(&Report::parse(&external).unwrap(), false).unwrap();
    assert_eq!(summary.mode, "level");
    std::fs::write(&path, changed.replace("0xC0000005", "0xC0000002")).unwrap();
    assert_ne!(report_key(&path).unwrap(), key);
    assert!(game_event(&report, false).is_err());
}

#[test]
fn automatic_requires_positive_new_consent_and_revoking_it_keeps_manual_sends() {
    let (_dir, q) = setup();
    assert_eq!(q.status().unwrap(), Status::default());
    assert!(!q.enqueue("new", example(), true).unwrap());
    assert_eq!(
        q.dispatch(|_, _| panic!("network without consent"))
            .unwrap(),
        Flush::default()
    );
    q.set_automatic(true).unwrap();
    let mut old = example();
    old.timestamp = "2001-01-01T00:00:00Z".into();
    assert!(!q.enqueue("old", old, true).unwrap());
    grant_before_example(&q);
    q.dismiss("local").unwrap();
    assert!(!q.enqueue("local", example(), true).unwrap());
    let manual = example();
    assert!(q.enqueue("local", manual.clone(), false).unwrap());
    assert_eq!(q.queued_event("local").unwrap(), Some(manual));
    assert!(q.enqueue("new", example(), true).unwrap());
    assert!(!q.enqueue("new", example(), false).unwrap());
    assert_eq!(q.status().unwrap().pending, 2);
    q.set_automatic(false).unwrap();
    assert_eq!(q.status().unwrap().pending, 1);
    assert!(q.pending("local").unwrap());
    assert!(!q.pending("new").unwrap());
    let other = Queue {
        destination: Some("https://elsewhere.invalid/v1/crashes".into()),
        ..q.clone()
    };
    assert_eq!(
        other.dispatch(|_, _| panic!("retargeted")).unwrap(),
        Flush::default()
    );
    assert!(q.pending("local").unwrap());
}

#[test]
fn a_build_without_a_receiver_keeps_the_grant_and_the_queue() {
    let (_dir, q) = setup();
    grant_before_example(&q);
    q.dismiss("asked again").unwrap();
    q.enqueue("asked again", example(), false).unwrap();
    let offline = Queue {
        destination: None,
        ..q.clone()
    };
    offline.dismiss("another").unwrap();
    assert!(offline.enqueue("new", example(), false).is_err());
    assert_eq!(
        offline.dispatch(|_, _| panic!("no receiver")).unwrap(),
        Flush::default()
    );
    let status = q.status().unwrap();
    assert!(status.automatic);
    assert_eq!(status.pending, 1);
    assert!(q.reviewed("another").unwrap());
    // Turning it off counts wherever it is done.
    offline.set_automatic(false).unwrap();
    assert!(!q.status().unwrap().automatic);
}

#[test]
fn a_damaged_queue_starts_again_without_consent() {
    let (_dir, q) = setup();
    grant_before_example(&q);
    q.enqueue("one", example(), true).unwrap();
    std::fs::write(q.dir.join("queue-v1.json"), "{\"destination\":").unwrap();
    assert_eq!(q.status().unwrap(), Status::default());
    assert!(q.dir.join("queue-v1.damaged.json").is_file());
    assert!(q.enqueue("one", example(), false).unwrap());
}

#[test]
fn a_closed_offer_is_not_made_again_but_can_be_sent() {
    let (_dir, q) = setup();
    q.enqueue("waiting", example(), false).unwrap();
    q.put_off(&["waiting".into(), "old".into()]).unwrap();
    assert!(q.pending("waiting").unwrap());
    assert!(q.reviewed("old").unwrap());
    assert!(q.enqueue("old", example(), false).unwrap());
}

#[test]
fn dispatch_checks_consent_between_requests_and_keeps_stable_ids() {
    let (_dir, q) = setup();
    grant_before_example(&q);
    let event = example();
    q.enqueue("one", event.clone(), true).unwrap();
    q.enqueue("two", example(), true).unwrap();
    let mut attempts = 0;
    q.dispatch(|_, e| {
        attempts += 1;
        assert_eq!(e.event_id, event.event_id);
        assert!(e.plugins.is_empty() && e.mods.is_empty());
        assert!(!serde_json::to_string(&e).unwrap().contains("addon"));
        q.set_automatic(false).unwrap();
        Outcome::Retry
    })
    .unwrap();
    assert_eq!(attempts, 1);
    assert_eq!(q.status().unwrap(), Status::default());
}

#[test]
fn retry_budget_and_queue_are_bounded() {
    let (_dir, q) = setup();
    for i in 0..MAX_PENDING {
        assert!(q.enqueue(&i.to_string(), example(), false).unwrap());
    }
    assert!(q.enqueue("overflow", example(), false).is_err());
    for i in 1..MAX_PENDING {
        q.dismiss(&i.to_string()).unwrap();
    }
    for i in 0..MAX_ATTEMPTS {
        q.with_state(true, |s| {
            s.pending[0].next_retry = 0;
            Ok(())
        })
        .unwrap();
        let stats = q.dispatch(|_, _| Outcome::Retry).unwrap();
        if i == MAX_ATTEMPTS - 1 {
            assert_eq!(stats.failed, 1);
            assert_eq!(stats.pending, 0);
        } else {
            assert_eq!(stats.failed, 0);
            assert_eq!(stats.pending, 1);
            assert!(q.status().unwrap().next_retry.unwrap() > now());
            q.dispatch(|_, _| panic!("retry too early")).unwrap();
        }
    }
}

#[test]
fn only_https_or_explicit_loopback_and_one_route() {
    assert_eq!(
        transport::normalize("https://example.org").unwrap(),
        "https://example.org/v1/crashes"
    );
    for url in [
        "file:///tmp/no",
        "http://example.org",
        "https://example.org?token=abc",
        "https://private@example.org",
        "http://127.0.0.1:7777@evil",
        "http://localhost:80",
        "https://example.org/user",
        "https://example.org#other",
    ] {
        assert!(transport::normalize(url).is_none());
    }
}

#[test]
fn lost_receipt_reuses_exact_request_after_restart_and_no_redirects() {
    let (_dir, mut q) = setup();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/crashes", listener.local_addr().unwrap());
    q.destination = Some(endpoint.clone());
    let event = example();
    let receipt = Receipt {
        event_id: event.event_id.clone(),
        group_id: 3,
    };
    let reply = serde_json::to_string(&receipt).unwrap();
    let worker = std::thread::spawn(move || {
        let mut original = Vec::new();
        for n in 0..3 {
            let (mut sock, _) = listener.accept().unwrap();
            sock.set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&sock);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
            }
            assert!(headers.starts_with("POST /v1/crashes HTTP/1.1"));
            let count = headers
                .to_ascii_lowercase()
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let mut body = vec![0; count];
            reader.read_exact(&mut body).unwrap();
            match n {
                0 => original = body, // Receiver committed, connection lost.
                1 => {
                    assert_eq!(body, original);
                    write!(sock, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}", reply.len()).unwrap();
                }
                _ => write!(sock, "HTTP/1.1 307 Temporary Redirect\r\nLocation: {endpoint}\r\nContent-Length: 0\r\n\r\n").unwrap(),
            }
        }
    });
    q.enqueue("one", event, false).unwrap();
    assert_eq!(q.flush().unwrap().pending, 1);
    let restarted = Queue {
        dir: q.dir.clone(),
        destination: q.destination.clone(),
    };
    restarted
        .with_state(true, |s| {
            s.pending[0].next_retry = 0;
            Ok(())
        })
        .unwrap();
    assert_eq!(restarted.flush().unwrap().sent, 1);
    assert_eq!(q.receipt("one").unwrap(), Some(receipt));
    assert!(!q.enqueue("one", example(), false).unwrap());
    q.enqueue("two", example(), false).unwrap();
    assert_eq!(q.flush().unwrap().failed, 1);
    worker.join().unwrap();
}

#[test]
fn legacy_loading_evidence_requires_the_right_module_build_and_fingerprint() {
    let e = loading_evidence(TEXT, &[]).unwrap();
    assert_eq!(e.requested, Some("point"));
    assert_eq!(e.observed, Some("level"));
    assert_eq!(e.latest_message.as_deref(), Some("iMsgStreamBeginLoad"));
    assert_eq!(e.making.as_deref(), Some("gf2/globals_global"));
    assert_eq!(e.waiting.len(), 3);
    assert_eq!(e.resource, Some(0x12da5a07));
    assert!(e.inferred);
    for other in [
        TEXT.replace("1.0.789.0", "1.0.790.0"),
        TEXT.replace("godfather2.exe", "other.exe"),
        TEXT.replace("0002138b", "0002138c"),
        TEXT.replace("C0000005", "C0000006"),
    ] {
        assert!(loading_evidence(&other, &[]).is_none());
        assert_eq!(
            game::event(&Report::parse(&other).unwrap(), false)
                .unwrap()
                .resource_id,
            None
        );
    }
    let explicit = TEXT.replace("[mods]", "[mods]\nresource: deadbeef");
    let e = loading_evidence(&explicit, &[]).unwrap();
    assert_eq!(e.resource, Some(0xdeadbeef));
    assert!(!e.inferred);
}

#[test]
fn the_requested_streams_require_a_unique_matching_local_launch() {
    let id = "0123456789abcdef0123456789abcdef";
    let text = TEXT.replace(
        "launch: mode=point",
        &format!("launch: id={id} mode=point origin=redirect"),
    );
    let entry = crash::launch::Entry {
        id: id.into(),
        time: String::new(),
        settings: [
            ("mode".into(), "point".into()),
            ("level".into(), "gf2\\Miami.str".into()),
            ("spawn".into(), "private-player".into()),
        ]
        .into(),
        outcome: "crash".into(),
        report: None,
        changes: vec![],
    };
    let resolve = |entries: &[crash::launch::Entry]| {
        loading_evidence_with_history(&text, &[], entries).unwrap()
    };
    let e = resolve(std::slice::from_ref(&entry));
    assert_eq!(e.game_build, "1.0.789.0");
    assert_eq!(e.reporter_version, "1.9.0");
    assert_eq!(e.origin, Some("redirect"));
    assert_eq!(e.laa, Some(true));
    assert_eq!(e.live, Some(false));
    assert_eq!(e.requested_streams, ["gf2/miami"]);
    assert_eq!(e.observed_streams, ["gf2/queens"]);
    assert_eq!(e.modules, ["addon.asi", "doctor_live.asi"]);
    assert_eq!(e.waiting.len(), 3);
    assert!(e.partial);
    assert!(!format!("{e:?}").contains("private-player"));
    assert!(resolve(&[]).requested_streams.is_empty());
    assert!(
        resolve(&[entry.clone(), entry.clone()])
            .requested_streams
            .is_empty()
    );
    let mut other = entry.clone();
    other.id = "different".into();
    assert!(resolve(&[other]).requested_streams.is_empty());
    let mut bad = entry;
    bad.settings
        .insert("level".into(), "gf2/miami C:\\secret".into());
    assert!(resolve(&[bad]).requested_streams.is_empty());
}

#[test]
fn an_old_report_does_not_infer_the_launch_from_the_current_loop_or_queue() {
    let text = TEXT
        .replace(
            "-private-player -stream gf2 queens",
            "(none in the game folder when the game started)",
        )
        .replace(
            "launch: mode=point laa=true live=false",
            "source: workspace staged outside the game",
        )
        .replace(
            "loaded: gf2/../private-player.str\nloaded: C:\\private-player.str",
            "records: 3, not loaded: 3\nloaded streams: 0",
        );
    let e = loading_evidence(&text, &[]).unwrap();
    assert_eq!(e.requested, None);
    assert_eq!(e.observed, None);
    assert_eq!(e.origin, None);
    assert_eq!(e.live, None);
    assert!(e.requested_streams.is_empty() && e.observed_streams.is_empty());
    assert_eq!(e.pending_count, Some(3));
    assert_eq!(e.loaded_count, Some(0));
    assert!(!e.partial);
    assert_eq!(e.modules.len(), 2);

    let ambiguous = text.replace("[mods]", "[mods]\nlaunch: mode=level\nlaunch: mode=menu");
    assert_eq!(loading_evidence(&ambiguous, &[]).unwrap().requested, None);
    let extra = text.replace(
        "loaded streams: 0",
        "loaded: gf2/queens.str\nloaded streams: 50",
    );
    let partial = loading_evidence(&extra, &[]).unwrap();
    assert_eq!(partial.loaded, ["gf2/queens"]);
    assert!(partial.partial);
}

#[test]
fn the_same_queue_can_be_seen_with_different_launch_settings_and_modules() {
    // Exercise the inspector with synthetic reports. This does not reproduce
    // the crash or substitute for running the Windows game.
    for (mode, cmd, observed) in [
        (
            "menu",
            "(none in the game folder when the game started)",
            None,
        ),
        ("level", "-stream gf2 queens", Some("level")),
    ] {
        for laa in [true, false] {
            for fixes in [true, false] {
                let mut text = TEXT
                    .replace("-private-player -stream gf2 queens", cmd)
                    .replace("mode=point laa=true", &format!("mode={mode} laa={laa}"));
                if fixes {
                    text = text.replace(
                        "[modules]",
                        "[modules]\n0x00001000-0x00002000 ModernFixes.asi",
                    );
                }
                let evidence = loading_evidence(&text, &[]).unwrap();
                assert_eq!(evidence.requested, Some(mode));
                assert_eq!(evidence.observed, observed);
                assert_eq!(evidence.laa, Some(laa));
                assert_eq!(
                    evidence.modules.iter().any(|m| m == "ModernFixes.asi"),
                    fixes
                );
                assert_eq!(evidence.waiting.len(), 3);
            }
        }
    }
    let cut = TEXT.replace(
        "-stream gf2 queens",
        &format!("{} -stream gf2 queen", "a".repeat(396)),
    );
    assert!(
        loading_evidence(&cut, &[])
            .unwrap()
            .observed_streams
            .is_empty()
    );
}
