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
    valid_stream(name).then(|| name.to_owned())
}

fn valid_stream(name: &str) -> bool {
    name.len() <= 160
        && (name.starts_with("gf2/") || name.starts_with("mp_"))
        && name.split('/').all(token)
}

/// The legacy EDX pattern is specific to one loader instruction and build.
fn at_loader(s: &crate::crash::Summary) -> bool {
    s.address == Some(0x0042138b)
        && s.place.split_once('+').is_some_and(|(module, offset)| {
            module.eq_ignore_ascii_case("godfather2.exe") && hex(offset) == Some(0x2138b)
        })
        && s.module.split_ascii_whitespace().nth(4) == Some("1.0.789.0")
        && s.exception.split_ascii_whitespace().next().and_then(hex) == Some(0xc0000005)
}

/// Local evidence is intentionally kept separate from the event payload.
/// The launch context describes the request. The ASI sees the physical
/// cmd.txt and a snapshot of the loader, possibly after a redirection.
#[derive(Debug)]
pub struct LoadingEvidence {
    pub repeats: usize,
    pub game_build: String,
    pub reporter_version: String,
    pub resource: Option<u32>,
    pub inferred: bool,
    pub making: Option<String>,
    /// First 48 recognized pending names, in report order.
    pub waiting: Vec<String>,
    pub pending_count: Option<usize>,
    pub loaded: Vec<String>,
    pub loaded_count: Option<usize>,
    pub partial: bool,
    pub latest_message: Option<String>,
    pub requested: Option<&'static str>,
    pub observed: Option<&'static str>,
    pub requested_streams: Vec<String>,
    pub observed_streams: Vec<String>,
    pub origin: Option<&'static str>,
    pub laa: Option<bool>,
    pub live: Option<bool>,
    /// ASI files and the loader from the module list at the fault, not
    /// scripts present in the current installation or listed before launch.
    pub modules: Vec<String>,
}

pub fn loading_evidence(text: &str, reports: &[CrashReport]) -> Option<LoadingEvidence> {
    loading_evidence_with_history(text, reports, &[])
}

fn stream_list<'a>(names: impl Iterator<Item = &'a str>, folder: &str) -> Vec<String> {
    // Keep an incomplete or malformed option from looking like a valid
    // request for just the recognized subset of its names.
    let mut list = Vec::new();
    for name in names {
        if list.len() == 48 || folder.len() + name.len() > 160 || name.starts_with('-') {
            return Vec::new();
        }
        let raw = format!("{folder}{name}")
            .replace('\\', "/")
            .to_ascii_lowercase();
        let name = raw.strip_suffix(".str").unwrap_or(&raw);
        if !valid_stream(name) {
            return Vec::new();
        }
        list.push(name.to_owned());
    }
    list
}

fn observed_streams(report: &Report) -> Vec<String> {
    let Some(cmd) = report.values("game", "cmd.txt").next() else {
        return Vec::new();
    };
    // A capture at the ASI's 400-character limit may end mid-name.
    if cmd.chars().take(400).count() == 400 {
        return Vec::new();
    }
    let mut args = cmd
        .split_ascii_whitespace()
        .skip_while(|a| *a != "-stream")
        .skip(1);
    let Some(folder) = args.next() else {
        return Vec::new();
    };
    stream_list(args, &format!("{folder}/"))
}

/// Resolve the requested streams only from an exact, unique launch ID.
/// Never guess from a timestamp, a nearby context.txt, or the queue.
pub fn loading_evidence_with_history(
    text: &str,
    reports: &[CrashReport],
    history: &[crate::crash::launch::Entry],
) -> Option<LoadingEvidence> {
    let report = Report::parse(text)?;
    let summary = report.summary();
    if !at_loader(&summary) {
        return None;
    }
    let streams = report.section("streams");
    let id = resource(&report, &summary);
    let mut records = report.values("mods", "launch");
    let record = records
        .next()
        .filter(|_| records.next().is_none())
        .unwrap_or_default();
    let field = |key| {
        let mut values = record
            .split_ascii_whitespace()
            .filter_map(|s| s.strip_prefix(key));
        values.next().filter(|_| values.next().is_none())
    };
    let requested = match field("mode=") {
        Some("menu") => Some("menu"),
        Some("level") => Some("level"),
        Some("point") => Some("point"),
        _ => None,
    };
    let requested_streams = field("id=")
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|id| {
            let mut matching = history.iter().filter(|e| e.id == id);
            matching.next().filter(|_| matching.next().is_none())
        })
        .filter(|e| {
            matches!(requested, Some("level" | "point"))
                && e.settings.get("mode").map(String::as_str) == requested
        })
        .and_then(|e| e.settings.get("level"))
        .map_or_else(Vec::new, |s| stream_list(s.split_ascii_whitespace(), ""));
    let list = |prefix| {
        streams
            .iter()
            .filter(|s| s.starts_with(prefix))
            .filter_map(|s| stream(s))
            .take(48)
            .collect::<Vec<_>>()
    };
    let waiting = list("waiting: ");
    let loaded = list("loaded: ");
    let pending_count = report
        .values("streams", "records")
        .next()
        .and_then(|s| s.split_once(", not loaded: ")?.1.parse().ok());
    let loaded_count = report
        .values("streams", "loaded streams")
        .next()
        .and_then(|s| s.parse().ok());
    let partial = streams.iter().any(|s| s == "# (more)")
        || pending_count.is_some_and(|n| n != waiting.len())
        || loaded_count.is_some_and(|n| n != loaded.len())
        || streams
            .iter()
            .filter(|s| s.starts_with("waiting: "))
            .count()
            != waiting.len()
        || streams.iter().filter(|s| s.starts_with("loaded: ")).count() != loaded.len();
    let modules = report
        .section("modules")
        .iter()
        .filter_map(|s| s.split_once(' '))
        .filter_map(|(range, name)| {
            let (start, end) = range.split_once('-')?;
            let name = name.trim();
            let lower = name.to_ascii_lowercase();
            (hex(start)? < hex(end)?
                && token(name)
                && (lower.ends_with(".asi") || lower == "dinput8.dll"))
                .then(|| name.to_owned())
        })
        .take(64)
        .collect();
    Some(LoadingEvidence {
        repeats: reports.iter().filter(|r| at_loader(&r.summary)).count(),
        game_build: version(summary.module.split_ascii_whitespace().nth(4)),
        reporter_version: version(summary.module.split_ascii_whitespace().nth(1)),
        resource: id,
        inferred: id.is_some() && explicit_resource(&report).is_none(),
        making: streams
            .iter()
            .filter(|s| s.starts_with("making objects of: "))
            .find_map(|s| stream(s)),
        waiting,
        pending_count,
        loaded,
        loaded_count,
        partial,
        latest_message: messages(&report).next(),
        requested,
        requested_streams,
        observed: crate::crash::launch::observed_mode(&report),
        observed_streams: observed_streams(&report),
        origin: match field("origin=") {
            Some("redirect") => Some("redirect"),
            Some("external") => Some("external"),
            Some("toolkit") => Some("toolkit"),
            Some("none") => Some("none"),
            _ => None,
        },
        laa: field("laa=").and_then(|s| s.parse().ok()),
        live: field("live=").and_then(|s| s.parse().ok()),
        modules,
    })
}

fn messages(report: &Report) -> impl Iterator<Item = String> + '_ {
    report
        .section("messages")
        .iter()
        .take_while(|l| !l.starts_with("# Each message once"))
        .filter_map(|l| message(l))
}

fn launch_fields(report: &Report) -> impl Iterator<Item = &str> {
    report
        .values("mods", "launch")
        .flat_map(str::split_ascii_whitespace)
}

fn explicit_resource(report: &Report) -> Option<u32> {
    report
        .values("mods", "resource")
        .next()
        .filter(|s| s.len() == 8)
        .and_then(|s| u32::from_str_radix(s, 16).ok())
}

fn resource(report: &Report, summary: &crate::crash::Summary) -> Option<u32> {
    if let Some(id) = explicit_resource(report) {
        return Some(id);
    }
    // Older reports have no resource field. The first mnl of globals_global
    // has size 82,632 and four identical GUID words. Only emit its known id.
    if at_loader(summary)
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
        messages: messages(report).take(48).collect(),
        mode: "unknown".into(),
        resource_id: resource(report, &s),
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
    if let Some(mode) = crate::crash::launch::observed_mode(report) {
        out.mode = mode.into();
    }
    for field in launch_fields(report) {
        match field.split_once('=') {
            Some(("mode", mode @ ("menu" | "level" | "point"))) => out.mode = mode.into(),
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
