//! A local, bounded inbox for the next GUI run. Never send from a panic hook.
use super::{PROGRAM, VERSION, log_dir, timestamp};
use crate::crash::delivery::{self, CrashEvent, Frame};
use std::path::PathBuf;
use std::time::SystemTime;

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
        module: frames
            .first()
            .map_or_else(|| source.into(), |f| f.module.clone()),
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
}
