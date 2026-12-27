//! A local, bounded inbox for the next GUI run. Never send from a panic hook.
use super::{PROGRAM, VERSION, log_dir, timestamp};
use crate::crash::delivery::{self, CrashEvent, Frame};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Summaries kept in the inbox; the oldest go first.
const KEEP: usize = 20;

pub fn inbox() -> Option<PathBuf> {
    log_dir().map(|d| d.join("panic-reports"))
}

// Symbol lines from std::backtrace only. The path, arguments and panic message
// never enter an event. In stripped builds there may be no symbols at all.
fn symbols(trace: &str) -> Vec<Frame> {
    trace
        .lines()
        .filter_map(|line| {
            let (index, symbol) = line.trim().split_once(": ")?;
            index.parse::<u32>().ok()?;
            let name = symbol
                .split("::")
                .take_while(|part| {
                    !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .collect::<Vec<_>>();
            if name.len() < 2
                || !matches!(
                    name[0],
                    "doctor_toolkit"
                        | "doctor_toolkit_gui"
                        | "doctor_toolkit_mods"
                        | "open_mod_manager"
                )
            {
                return None;
            }
            let module = name.join(".");
            (module.len() <= 96 && !module.starts_with("doctor_toolkit.report."))
                .then_some(Frame { module, offset: 0 })
        })
        .take(24)
        .collect()
}

/// The source file of a panic as one identifier: `doctor-toolkit-gui.src.app.rs`,
/// `epaint-0.37.0.src.text.rs`, `std.src.io.mod.rs`. Release builds are stripped, so
/// this and the line are all that tells two panics apart. Folders before the
/// crate belong to the machine of the build and never enter an event.
fn source_file(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let src = parts.iter().rposition(|p| *p == "src").filter(|&i| i > 0)?;
    let name = parts[src - 1..].join(".");
    (name.len() <= 96
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    .then_some(name)
}

/// Removes the oldest summaries above [`KEEP`]: their names begin with the time.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<_> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("panic-") && n.ends_with(".json"))
        .collect();
    names.sort_unstable();
    let extra = names.len().saturating_sub(KEEP);
    for name in &names[..extra] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

pub(super) fn record(info: &std::panic::PanicHookInfo<'_>, trace: &str) {
    let source = match PROGRAM.get().map(String::as_str) {
        Some("doctor-toolkit-gui") => "editor",
        Some("open-mod-manager") => "mods",
        _ => return,
    };
    let (Some(dir), Ok(event_id)) = (inbox(), delivery::new_event_id()) else {
        return;
    };
    let frames = symbols(trace);
    // For Rust panics the grouping location is a source line in this build.
    let offset = info.location().map_or(0, |l| u64::from(l.line()));
    let event = CrashEvent {
        schema: delivery::VERSION,
        event_id,
        timestamp: timestamp(SystemTime::now()),
        source: source.into(),
        game_build: "unknown".into(),
        toolkit_version: VERSION.into(),
        os: std::env::consts::OS.into(),
        code: "panic".into(),
        mode: "unknown".into(),
        module: info
            .location()
            .and_then(|l| source_file(l.file()))
            .or_else(|| frames.first().map(|f| f.module.clone()))
            .unwrap_or_else(|| source.into()),
        offset,
        frames,
        ..Default::default()
    };
    if event.validate().is_err() || std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Ok(data) = serde_json::to_vec(&event) else {
        return;
    };
    let name = format!(
        "panic-{}-{}.json",
        event.timestamp.replace(':', ""),
        event.event_id
    );
    let _ = crate::atomic::write(&dir.join(name), &data);
    prune(&dir);
}

#[cfg(test)]
mod tests {
    #[test]
    fn symbols_omit_paths_arguments_and_foreign_frames() {
        let trace = "   0: doctor_toolkit_gui::app::load\n at /home/user/source.rs:10:2\n 1: foreign::token\n2: doctor_toolkit::report::install_panic_hook\n3: doctor_toolkit::game::open\n";
        let names = super::symbols(trace)
            .into_iter()
            .map(|f| f.module)
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            ["doctor_toolkit_gui.app.load", "doctor_toolkit.game.open"]
        );
    }

    #[test]
    fn the_source_file_names_the_place_without_folders_of_the_build_machine() {
        for (path, expected) in [
            (
                "crates/doctor-toolkit-gui/src/app/play.rs",
                Some("doctor-toolkit-gui.src.app.play.rs"),
            ),
            (
                r"C:\Users\private\.cargo\registry\src\index-1\epaint-0.37.0\src\text.rs",
                Some("epaint-0.37.0.src.text.rs"),
            ),
            (
                "/rustc/abc/library/std/src/io/mod.rs",
                Some("std.src.io.mod.rs"),
            ),
            ("/home/private/one.rs", None),
            ("src/main.rs", None),
            ("crates/имя/src/main.rs", None),
        ] {
            assert_eq!(super::source_file(path).as_deref(), expected, "{path}");
        }
    }

    #[test]
    fn the_inbox_keeps_the_newest_summaries_and_other_files() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..super::KEEP + 3 {
            std::fs::write(dir.path().join(format!("panic-2026{n:03}.json")), "{}").unwrap();
        }
        std::fs::write(dir.path().join("a note.txt"), "").unwrap();
        super::prune(dir.path());
        let mut left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort_unstable();
        assert_eq!(left.len(), super::KEEP + 1);
        assert_eq!(left[0], "a note.txt");
        assert_eq!(left[1], "panic-2026003.json");
    }
}
