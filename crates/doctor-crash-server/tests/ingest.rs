//! Real loopback requests, a temporary SQLite file and a synthetic event.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use doctor_crash_protocol::{MAX_BYTES, Receipt};
use rusqlite::Connection;
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_doctor-crash-server");
const EVENT: &str = include_str!("event.json");

struct Server {
    process: Child,
    addr: SocketAddr,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Server {
    fn start(db: &Path) -> Self {
        let mut process = Command::new(BIN)
            .arg("--db")
            .arg(db)
            .args(["serve", "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(process.stderr.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        let addr: SocketAddr = line
            .trim()
            .strip_prefix("listening on ")
            .expect(&line)
            .parse()
            .unwrap();
        assert!(addr.ip().is_loopback());
        Self { process, addr }
    }

    fn request(&self, route: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        write!(stream, "{route} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let (headers, body) = reply.split_once("\r\n\r\n").unwrap();
        (
            headers.split_whitespace().nth(1).unwrap().parse().unwrap(),
            body.to_owned(),
        )
    }

    fn post(&self, body: &str, status: u16) -> Receipt {
        let (got, response) = self.request("POST /v1/crashes", body);
        assert_eq!(got, status);
        serde_json::from_str(&response).unwrap()
    }
}

fn cli(db: &Path, args: &[&str]) -> String {
    let output = Command::new(BIN)
        .arg("--db")
        .arg(db)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn restart_replay_and_second_event_make_one_group() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("crashes.sqlite");
    let first = Server::start(&db).post(EVENT, 201);
    let server = Server::start(&db);
    let mut event: Value = serde_json::from_str(EVENT).unwrap();
    assert_eq!(server.post(&event.to_string(), 200), first);
    event["timestamp"] = json!("2026-01-02T03:05:06Z");
    assert_eq!(
        server.request("POST /v1/crashes", &event.to_string()).0,
        409
    );
    event["event_id"] = json!(format!("{:032x}", 2));
    event["toolkit_version"] = json!("1.9.1");
    let second = server.post(&event.to_string(), 201);
    assert_eq!(first.group_id, second.group_id);
    assert_ne!(first.event_id, second.event_id);

    let groups = cli(&db, &["groups"]);
    assert_eq!(groups.lines().count(), 2);
    assert!(groups.contains("\t0x2138b\t2\t"));
    assert!(groups.contains("1.9.1"));
    let ids = cli(&db, &["events", &first.group_id.to_string()]);
    assert_eq!(ids.lines().count(), 3);
    assert!(ids.contains(&first.event_id) && ids.contains(&second.event_id));
    let detail = cli(&db, &["show", &second.event_id]);
    assert_eq!(serde_json::from_str::<Value>(&detail).unwrap(), event);

    event["source"] = json!("editor");
    event["event_id"] = json!(format!("{:032x}", 3));
    let editor = server.post(&event.to_string(), 201);
    assert_ne!(editor.group_id, first.group_id);
    event["event_id"] = json!(format!("{:032x}", 4));
    event["toolkit_version"] = json!("1.9.2");
    assert_ne!(
        server.post(&event.to_string(), 201).group_id,
        editor.group_id
    );
}

#[test]
fn rejects_bad_data_and_has_no_public_read_api() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("crashes.sqlite");
    let server = Server::start(&db);
    for (route, body, expected) in [
        ("POST /v1/crashes", "{", 400),
        ("GET /v1/crashes", "", 405),
        ("GET /v1/crashes/1", "", 404),
        ("POST /v1/crashes", &" ".repeat(MAX_BYTES + 1), 413),
        (
            "POST /v1/crashes",
            &EVENT.replace("godfather2.exe", "private/path.exe"),
            422,
        ),
        (
            "POST /v1/crashes",
            &EVENT.replace("\"schema\": 1", "\"schema\": 2"),
            422,
        ),
        (
            "POST /v1/crashes",
            &EVENT.replace("\"mods\": []", "\"private\": []"),
            422,
        ),
    ] {
        let (status, response) = server.request(route, body);
        assert_eq!(status, expected);
        assert!(!response.contains("private"));
    }
    assert_eq!(cli(&db, &["groups"]).lines().count(), 1);
    server.post(
        &(EVENT.to_owned() + &" ".repeat(MAX_BYTES - EVENT.len())),
        201,
    );
}

#[test]
fn failed_write_rolls_back_signature_and_expiry_uses_server_clock() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("crashes.sqlite");
    let server = Server::start(&db);
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER refusal BEFORE INSERT ON events BEGIN SELECT RAISE(FAIL, 'test'); END;",
    )
    .unwrap();
    assert_eq!(server.request("POST /v1/crashes", EVENT).0, 503);
    assert_eq!(
        conn.query_row("SELECT count(*) FROM signatures", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    conn.execute_batch("DROP TRIGGER refusal;").unwrap();
    let before = server.post(EVENT, 201);
    drop(server);
    conn.execute_batch("UPDATE events SET received = unixepoch() - 91*86400;")
        .unwrap();
    let server = Server::start(&db);
    assert_eq!(cli(&db, &["groups"]).lines().count(), 1);
    assert_ne!(server.post(EVENT, 201).group_id, before.group_id);
}

#[test]
fn game_comparison_orders_releases_numerically_and_keeps_unknown_versions() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("crashes.sqlite");
    let server = Server::start(&db);
    let args = [
        "dashboard",
        "--group",
        "1",
        "--days",
        "2",
        "--compare-version",
        "1.10.0",
        "--limit",
        "1",
    ];
    assert!(cli(&db, &args).contains("Результат неизвестен"));
    let first = server.post(EVENT, 201);
    assert_eq!(first.group_id, 1);
    server.post(EVENT, 200);
    assert!(cli(&db, &args).contains("Результат неизвестен"));

    let mut event: Value = serde_json::from_str(EVENT).unwrap();
    event["plugins"] = json!(["private.asi"]);
    event["mode"] = json!("unknown");
    event["resource_id"] = Value::Null;
    event["messages"] = json!([]);
    for (i, version) in [
        "unknown",
        "1.10.0-rc.1",
        "1.11.0",
        "1.10.0",
        "1.10.0",
        "2.0.0",
    ]
    .iter()
    .enumerate()
    {
        event["event_id"] = json!(format!("{:032x}", i + 2));
        event["toolkit_version"] = json!(version);
        assert_eq!(server.post(&event.to_string(), 201).group_id, 1);
    }
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE events SET received=unixepoch('now','start of day')-86401 WHERE event_id=?1",
        [format!("{:032x}", 7)],
    )
    .unwrap();
    conn.execute(
        "UPDATE events SET received=unixepoch('now','start of day')-60 WHERE event_id=?1",
        [format!("{:032x}", 4)],
    )
    .unwrap();
    let last: String = conn
        .query_row(
            "SELECT datetime(received,'unixepoch') FROM events WHERE event_id=?1",
            [format!("{:032x}", 4)],
            |r| r.get(0),
        )
        .unwrap();
    event["event_id"] = json!(format!("{:032x}", 8));
    event["game_build"] = json!("1.0.700.0");
    assert_ne!(server.post(&event.to_string(), 201).group_id, 1);
    let html = cli(&db, &args);
    assert!(html.contains("Есть повторные отчёты"));
    assert!(html.contains("Версию удалось определить у 4 из 6"));
    assert!(html.contains("известной версией — 3"));
    assert!(html.contains(&format!(
        "<td>После</td><td>{last}</td><td>1.11.0</td><td>0</td><td>0</td><td>0</td><td>1</td>"
    )));
    assert!(html.contains("<td>1</td><td>1</td><td>1</td><td>1</td>"));
    for field in [
        &first.event_id,
        "private.asi",
        "gf2/",
        "2.0.0",
        "1.0.700.0",
        "https:",
        "http:",
    ] {
        assert!(!html.contains(field));
    }
}

#[test]
fn comparison_of_tool_builds_needs_explicit_compatible_groups() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("crashes.sqlite");
    let server = Server::start(&db);
    let mut event: Value = serde_json::from_str(EVENT).unwrap();
    for (i, source, version) in [
        (1, "editor", "1.9.0"),
        (2, "editor", "1.10.0"),
        (3, "mods", "1.10.0"),
    ] {
        event["source"] = json!(source);
        event["toolkit_version"] = json!(version);
        event["event_id"] = json!(format!("{i:032x}"));
        event["offset"] = json!(i * 10);
        assert_eq!(server.post(&event.to_string(), 201).group_id, i);
    }
    let args = [
        "dashboard",
        "--group",
        "1",
        "--compare-version",
        "1.10.0",
        "--compare-group",
        "2",
    ];
    let one = cli(&db, &args[..5]);
    assert!(one.contains("Результат неизвестен"));
    let both = cli(&db, &args);
    assert!(both.contains("Есть повторные отчёты"));
    assert!(both.contains("Версию удалось определить у 2 из 2"));
    assert!(both.contains("Принято отчётов<strong>1</strong>"));
    assert!(!both.contains("Есть ID ресурса"));
    for args in [
        &[
            "--group",
            "1",
            "--compare-version",
            "1.10.0",
            "--compare-group",
            "3",
        ][..],
        &[
            "--group",
            "1",
            "--compare-version",
            "1.10.0",
            "--compare-group",
            "1",
        ],
        &["--group", "1", "--compare-version", "1.10.0-rc.1"],
        &["--compare-version", "1.10.0"],
        &["--group", "1", "--compare-group", "2"],
    ] {
        let out = Command::new(BIN)
            .arg("--db")
            .arg(&db)
            .arg("dashboard")
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
    }
}

#[test]
fn dashboard_is_an_offline_snapshot_scoped_by_receipt_day_and_group() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("crashes.sqlite");
    let server = Server::start(&db);
    let args = ["dashboard", "--days", "2"];
    assert!(cli(&db, &args).contains("отчётов нет"));
    let first = server.post(EVENT, 201);
    server.post(EVENT, 200);
    let mut event: Value = serde_json::from_str(EVENT).unwrap();
    event["event_id"] = json!(format!("{:032x}", 2));
    event["toolkit_version"] = json!("2.1.0");
    event["laa"] = Value::Null;
    event["live"] = json!(false);
    event["plugins"] = json!(["private.asi"]);
    event["resource_id"] = Value::Null;
    let second = server.post(&event.to_string(), 201);
    event["event_id"] = json!(format!("{:032x}", 3));
    event["source"] = json!("editor");
    event["module"] = json!("editor.exe");
    server.post(&event.to_string(), 201);
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE events SET received=unixepoch('now','start of day')-1 WHERE event_id=?1",
        [&second.event_id],
    )
    .unwrap();
    let html = cli(&db, &args);
    assert!(html.contains("Принято отчётов<strong>3</strong>"));
    assert!(html.contains("Групп сбоев<strong>2</strong>"));
    assert!(html.contains("Версий тулкита<strong>2</strong>"));
    assert!(html.contains("<td>—</td><td>нет</td>"));
    assert!(html.contains("editor.exe"));
    assert!(html.contains("default-src 'none'"));
    assert!(html.contains("<td>iMsgGameDatabaseLoading</td>"));
    assert!(html.contains("<td>0x12da5a07</td>"));
    for field in [
        &first.event_id,
        &second.event_id,
        "private.asi",
        "gf2/",
        "http:",
        "https:",
    ] {
        assert!(!html.contains(field));
    }
    let one = cli(
        &db,
        &[
            "dashboard",
            "--days",
            "1",
            "--group",
            &first.group_id.to_string(),
        ],
    );
    assert!(one.contains("Принято отчётов<strong>1</strong>"));
    assert!(!one.contains("2.1.0") && !one.contains("editor.exe"));
    let limited = cli(&db, &["dashboard", "--limit", "1"]);
    assert_eq!(limited.matches("<tbody><tr>").count(), 3);
    assert!(!limited.contains("</tr><tr>"));

    // Even a manually modified backup can't inject markup.
    conn.execute("UPDATE signatures SET module='<script>&'", [])
        .unwrap();
    let html = cli(&db, &args);
    assert!(!html.contains("<script>"));
    assert!(html.contains("&lt;script&gt;&amp;"));
    assert_eq!(server.request("GET /dashboard", "").0, 404);
}

#[test]
fn online_backup_restores_receipts_and_never_replaces_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("live.sqlite");
    let snapshot = dir.path().join("Копия базы.sqlite");
    let restored = dir.path().join("restored.sqlite");
    let server = Server::start(&db);
    let first = server.post(EVENT, 201);
    let mut event: Value = serde_json::from_str(EVENT).unwrap();
    event["event_id"] = json!(format!("{:032x}", 2));
    event["offset"] = json!(2048);
    let body = event.to_string();
    let second = server.post(&body, 201);
    let groups = cli(&db, &["groups"]);
    let output = snapshot.to_str().unwrap();
    assert!(cli(&db, &["backup", output]).contains("2 events, 2 groups"));
    event["event_id"] = json!(format!("{:032x}", 3));
    server.post(&event.to_string(), 201);
    assert_ne!(cli(&db, &["groups"]), groups);
    let old = std::fs::read(&snapshot).unwrap();
    assert!(
        !Command::new(BIN)
            .arg("--db")
            .arg(&db)
            .arg("backup")
            .arg(output)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(std::fs::read(&snapshot).unwrap(), old);
    cli(&snapshot, &["backup", restored.to_str().unwrap()]);
    let restarted = Server::start(&restored);
    assert_eq!(restarted.post(EVENT, 200), first);
    assert_eq!(restarted.post(&body, 200), second);
    assert_eq!(cli(&restored, &["groups"]), groups);
    assert_eq!(std::fs::read(&snapshot).unwrap(), old);
}

#[test]
fn failed_backup_leaves_no_partial_file_or_new_source() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("absent.sqlite");
    let out = dir.path().join("copy.sqlite");
    let failed = || {
        assert!(
            !Command::new(BIN)
                .arg("--db")
                .arg(&src)
                .arg("backup")
                .arg(&out)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!out.exists());
    };
    failed();
    assert!(!src.exists());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    std::fs::write(&src, b"not a database").unwrap();
    failed();
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    std::fs::remove_file(&src).unwrap();
    let server = Server::start(&src);
    server.post(EVENT, 201);
    std::fs::write(dir.path().join("copy.sqlite-wal"), b"old database").unwrap();
    failed();
}
