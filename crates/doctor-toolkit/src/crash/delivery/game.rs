//! Translate only known records from the local game report. Never forward a
//! line or section, including arguments, Lua errors, addresses or dump paths.

use super::{CrashEvent, Frame, Result, VERSION, invalid, new_event_id, read_local};
use crate::crash::{CrashReport, Report};

/// Construct the exact event for preview and submission.
pub fn game_event(report: &CrashReport, include_names: bool) -> Result<CrashEvent> {
    let bytes = read_local(&report.path)?;
    let parsed = std::str::from_utf8(&bytes)
        .ok()
        .and_then(Report::parse)
        .ok_or_else(|| invalid("invalid game report"))?;
    if parsed.summary() != report.summary {
        return Err(invalid("the game report changed, reopen it to review"));
    }
    event(&parsed, include_names)
}

fn token(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && s != "."
        && !s.contains("..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn version(s: Option<&str>) -> String {
    s.filter(|v| token(v) && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .unwrap_or("unknown")
        .to_owned()
}

fn hex(word: &str) -> Option<u32> {
    u32::from_str_radix(word.strip_prefix("0x")?, 16).ok()
}

fn system_module(name: &str) -> bool {
    matches!(
        name,
        "godfather2.exe"
            | "kernel32.dll"
            | "kernelbase.dll"
            | "ntdll.dll"
            | "user32.dll"
            | "doctor_crash.asi"
            | "doctor_live.asi"
            | "doctor_render.asi"
            | "doctor_cheats.asi"
            | "doctor_platform.asi"
    )
}

fn frame(word: &str, include_names: bool) -> Option<Frame> {
    let (module, offset) = word.split_once('+')?;
    let module = module.to_ascii_lowercase();
    let module = if system_module(&module)
        || (include_names && token(&module) && module.ends_with(".asi"))
    {
        module
    } else {
        "other".to_owned()
    };
    Some(Frame {
        module,
        offset: hex(offset)?.into(),
    })
}

/// Enforce the automatic policy again at enqueue and before transmission,
/// even if a caller accidentally supplied an event from a manual preview.
pub(super) fn redact(event: &mut CrashEvent) {
    event.mods.clear();
    event.plugins.clear();
    if event.source == "game" {
        for module in event
            .frames
            .iter_mut()
            .map(|f| &mut f.module)
            .chain([&mut event.module])
        {
            if !system_module(module) {
                *module = "other".into();
            }
        }
    }
}

fn message(line: &str) -> Option<String> {
    let mut words = line.split_ascii_whitespace();
    words.next()?.parse::<f64>().ok()?;
    if words.next()? != "s" {
        return None;
    }
    words.next()?.strip_prefix('#')?.parse::<u32>().ok()?;
    let id = hex(words.next()?)?;
    // The local table, not a string from the log.
    Some(
        doctor_toolkit_live::crash::engine_message(id)
            .filter(|s| token(s))
            .map_or_else(|| format!("{id:#010x}"), str::to_owned),
    )
}

fn stream(line: &str) -> Option<String> {
    let value = line
        .strip_prefix("making objects of: ")
        .or_else(|| line.strip_prefix("loaded: "))
        .or_else(|| {
            line.strip_prefix("waiting: state ")?
                .split_ascii_whitespace()
                .nth(3)
        })?;
    let path = value.replace('\\', "/").to_ascii_lowercase();
    let name = path.strip_suffix(".str")?;
    (name.len() <= 160
        && (name.starts_with("gf2/") || name.starts_with("mp_"))
        && name.split('/').all(token))
    .then(|| name.to_owned())
}

fn resource(report: &Report, address: Option<u32>) -> Option<u32> {
    if let Some(id) = report
        .values("mods", "resource")
        .next()
        .filter(|s| s.len() == 8)
        .and_then(|s| u32::from_str_radix(s, 16).ok())
    {
        return Some(id);
    }
    // Older reports have no resource field. The first mnl of globals_global
    // has size 82,632 and four identical GUID words. Only emit its known id.
    if address == Some(0x0042138b)
        && report.section("streams").iter().any(|line| {
            line.starts_with("making objects of: ")
                && stream(line).as_deref() == Some("gf2/globals_global")
        })
    {
        for line in report.section("registers") {
            if let Some((_, words)) = line
                .strip_prefix("memory at edx ")
                .and_then(|s| s.split_once(':'))
            {
                let w: Vec<_> = words.split_ascii_whitespace().take(11).collect();
                if w.len() == 11
                    && w[3].eq_ignore_ascii_case("C8420100")
                    && w[7..].iter().all(|s| s.eq_ignore_ascii_case("075ADA12"))
                {
                    return Some(0x12da5a07);
                }
            }
        }
    }
    None
}

pub(super) fn event(report: &Report, include_names: bool) -> Result<CrashEvent> {
    let s = report.summary();
    let utc = s
        .time
        .split_once(" UTC")
        .map(|(time, _)| time)
        .ok_or_else(|| invalid("crash report without UTC time"))?;
    let code = s
        .exception
        .split_ascii_whitespace()
        .next()
        .and_then(hex)
        .ok_or_else(|| invalid("crash report without exception"))?;
    let fault = frame(&s.place, include_names).unwrap_or_else(|| Frame {
        module: "unknown".into(),
        offset: 0,
    });
    let head: Vec<_> = s.module.split_ascii_whitespace().take(5).collect();
    let mut out = CrashEvent {
        schema: VERSION,
        event_id: new_event_id()?,
        timestamp: format!("{}Z", utc.replace(' ', "T")),
        source: "game".into(),
        game_build: version(head.get(4).copied()),
        toolkit_version: version(head.get(1).copied()),
        os: match std::env::consts::OS {
            os @ ("windows" | "linux" | "macos") => os,
            _ => "unknown",
        }
        .into(),
        code: format!("{code:#010x}"),
        module: fault.module,
        offset: fault.offset,
        frames: report
            .section("stack")
            .iter()
            .filter_map(|line| {
                let word = line.strip_prefix("esp+")?.split_ascii_whitespace().nth(2)?;
                frame(word, include_names)
            })
            .take(48)
            .collect(),
        messages: report
            .section("messages")
            .iter()
            .take_while(|l| !l.starts_with("# Each message once"))
            .filter_map(|l| message(l))
            .take(48)
            .collect(),
        mode: "unknown".into(),
        resource_id: resource(report, s.address),
        ..Default::default()
    };
    for name in report.section("streams").iter().filter_map(|s| stream(s)) {
        if !out.streams.contains(&name) {
            out.streams.push(name);
            if out.streams.len() == 48 {
                break;
            }
        }
    }
    // A missing physical cmd.txt may be redirected by Live. Do not infer a
    // menu launch from it, or a startup choice from the current main loop.
    if let Some(cmd) = report.values("game", "cmd.txt").next() {
        if cmd.split_ascii_whitespace().any(|s| s == "-stream") {
            out.mode = if cmd.split_ascii_whitespace().any(|s| s == "-playerspawn") {
                "point"
            } else {
                "level"
            }
            .into();
        }
    }
    for field in report
        .values("mods", "launch")
        .flat_map(str::split_ascii_whitespace)
    {
        match field.split_once('=') {
            Some(("mode", mode @ ("menu" | "level" | "point" | "unknown"))) => {
                out.mode = mode.into()
            }
            Some(("laa", v)) => out.laa = v.parse().ok(),
            Some(("live", v)) => out.live = v.parse().ok(),
            _ => {}
        }
    }
    if include_names {
        out.mods = report
            .values("mods", "mod")
            .filter_map(|s| s.split_once(" | "))
            .map(|(id, _)| id)
            .filter(|s| token(s))
            .take(48)
            .map(str::to_owned)
            .collect();
        out.plugins = report
            .section("modules")
            .iter()
            .filter_map(|s| s.split_once(' '))
            .map(|(_, name)| name.trim().to_ascii_lowercase())
            .filter(|name| token(name) && name.ends_with(".asi") && !system_module(name))
            .take(48)
            .collect();
    }
    out.validate().map_err(invalid)?;
    Ok(out)
}
