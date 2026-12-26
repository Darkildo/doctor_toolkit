//! Run with DOCTOR_TEST_CRASH_SERVER set to a built local receiver.
//! A child process gets isolated settings and can only reach the test listener.
use doctor_toolkit::crash::{
    self,
    delivery::{Queue, game_event, report_key},
};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires a built doctor-crash-server"]
fn delivery_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("Проверка доставки 1.db");
    let server = std::env::var_os("DOCTOR_TEST_CRASH_SERVER").expect("path to doctor-crash-server");
    let mut child = Running(
        Command::new(&server)
            .arg("--db")
            .arg(&db)
            .args(["serve", "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    let mut stderr = BufReader::new(child.0.stderr.take().unwrap());
    stderr.read_line(&mut line).unwrap();
    let addr = line
        .trim()
        .strip_prefix("listening on 127.0.0.1:")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "isolated_sender"])
        .env("DOCTOR_TOOLKIT_LOG_DIR", dir.path())
        .env("DOCTOR_CRASH_ENDPOINT", format!("http://127.0.0.1:{addr}"))
        .env("DOCTOR_SYNTHETIC_REPORTS", "1")
        .status()
        .unwrap();
    assert!(status.success());
    drop(child);
    let groups = Command::new(&server)
        .arg("--db")
        .arg(&db)
        .arg("groups")
        .output()
        .unwrap();
    assert!(groups.status.success());
    let output = String::from_utf8(groups.stdout).unwrap();
    assert!(output.contains("godfather2.exe"), "{output}");
    assert!(!output.contains("private"));
    let html = Command::new(server)
        .arg("--db")
        .arg(&db)
        .arg("dashboard")
        .output()
        .unwrap();
    assert!(html.status.success());
    let page = String::from_utf8(html.stdout).unwrap();
    assert!(page.contains("Принято отчётов<strong>2</strong>"));
    assert!(page.contains("Групп сбоев<strong>1</strong>"));
    assert!(!page.contains("private"));
}

#[test]
#[ignore = "child of delivery_round_trip"]
fn isolated_sender() {
    if std::env::var_os("DOCTOR_SYNTHETIC_REPORTS").is_none() {
        return;
    }
    assert!(
        doctor_toolkit::crash::delivery::endpoint()
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let dir = tempfile::tempdir().unwrap();
    let folder = crash::dir(dir.path());
    std::fs::create_dir_all(&folder).unwrap();
    let q = Queue::open().unwrap();
    assert!(!q.status().unwrap().automatic);
    for sec in [10, 20] {
        let text = format!(
            "doctor_crash 1.9.0 on PC 1.0.789.0 (build of 2009-10-05)
time: 2026-03-12 03:10:{sec} UTC (local)

[exception]
code: 0xC0000005 ACCESS_VIOLATION (read of 0x0000000c)
address: 0x0042138b godfather2.exe+0x0002138b

[game]
arguments: private-user
cmd.txt: (none in the game folder when the game started)

[mods]
launch: mode=level laa=true live=false
mod: private | 1 | Example

[streams]
making objects of: gf2\\globals_global.str
waiting: state 0  id 0x00000003  gf2\\queens.str
"
        );
        std::fs::write(folder.join(format!("crash-20260312-0310{sec}.txt")), text).unwrap();
    }
    let mut receipts = vec![];
    for report in crash::reports(dir.path()) {
        let key = report_key(&report.path).unwrap();
        let e = game_event(&report, false).unwrap();
        assert_eq!(e.mode, "level");
        assert!(!serde_json::to_string(&e).unwrap().contains("private"));
        assert!(!q.enqueue(&key, e.clone(), true).unwrap());
        assert!(q.enqueue(&key, e.clone(), false).unwrap());
        assert_eq!(Queue::open().unwrap().flush().unwrap().sent, 1);
        assert!(!q.enqueue(&key, e, false).unwrap());
        receipts.push(q.receipt(&key).unwrap().unwrap());
    }
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[0].group_id, receipts[1].group_id);
    assert_ne!(receipts[0].event_id, receipts[1].event_id);
    assert_eq!(q.status().unwrap().pending, 0);
}
