//! Link reports to a particular launch even when the game sees a redirected
//! cmd.txt. Never read arbitrary command lines, environment or file contents.
use super::{CONTEXT_FILE, Report, dir};
use crate::{
    atomic,
    play::start::{CMD_FILE, StartOptions},
    report,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub time: String,
    pub settings: BTreeMap<String, String>,
    pub outcome: String,
    pub report: Option<String>,
    pub changes: Vec<String>,
}

fn location(root: &Path) -> Option<PathBuf> {
    let path = root.canonicalize().ok()?;
    let key = crate::workspace::store::sha256_hex(path.as_os_str().as_encoded_bytes());
    Some(report::log_dir()?.join(format!("starts-{}.json", &key[..16])))
}

pub fn history(root: &Path) -> Vec<Entry> {
    location(root)
        .and_then(|path| fs::read(path).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn mode(root: &Path, options: &StartOptions, staged: bool) -> (&'static str, &'static str) {
    if options.is_empty() {
        return if root.join(CMD_FILE).is_file() {
            ("unknown", "external")
        } else {
            ("menu", "none")
        };
    }
    let choice = if options.spawn.is_some() {
        "point"
    } else if options.streams.is_empty() {
        "menu"
    } else {
        "level"
    };
    (choice, if staged { "redirect" } else { "toolkit" })
}

/// What the ASI actually saw on disk. A redirected launch may have no
/// physical cmd.txt. Never persist its arbitrary arguments or infer a menu.
pub(super) fn observed_mode(report: &Report) -> Option<&'static str> {
    let cmd = report.values("game", "cmd.txt").next()?;
    let has = |flag| cmd.split_ascii_whitespace().any(|arg| arg == flag);
    has("-stream").then(|| {
        if has("-playerspawn") {
            "point"
        } else {
            "level"
        }
    })
}

fn asi(root: &Path) -> String {
    let mut names: Vec<_> = fs::read_dir(root.join(crate::live::SCRIPTS_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|s| s.to_ascii_lowercase().ends_with(".asi") && !s.contains(char::is_control))
        .collect();
    names.sort();
    names.join(", ")
}

fn difference(previous: &Entry, next: &Entry) -> Vec<String> {
    next.settings
        .iter()
        .filter_map(|(k, v)| {
            let before = previous.settings.get(k)?;
            (before != v).then(|| format!("{k}  {before} → {v}"))
        })
        .collect()
}

/// Only a successful exit of the tracked, non-detached child establishes
/// a baseline. No report by itself proves that the game loaded.
pub struct Trace {
    root: PathBuf,
    entry: Entry,
    context: Option<(PathBuf, Vec<u8>, Vec<u8>)>,
}

impl Trace {
    pub fn begin(
        root: &Path,
        mirror: Option<&Path>,
        options: &StartOptions,
        staged: bool,
        live: bool,
        edits: &str,
    ) -> Option<Self> {
        let id = super::delivery::new_event_id().ok()?;
        let (mode, origin) = mode(root, options, staged);
        let laa = mirror.is_some();
        let launch_root = mirror.unwrap_or(root);
        let line = format!("id={id} mode={mode} origin={origin} laa={laa} live={live}");
        let mut settings = BTreeMap::new();
        for (k, v) in [
            ("toolkit", report::VERSION.to_owned()),
            (
                "game",
                crate::edition::game_edition(root).unwrap_or_else(|| "unknown".into()),
            ),
            ("mode", mode.into()),
            ("origin", origin.into()),
            ("level", options.streams.join(" ")),
            ("spawn", options.spawn.clone().unwrap_or_default()),
            ("LAA", laa.to_string()),
            ("Live", live.to_string()),
            ("ASI", asi(launch_root)),
            ("edits", edits.into()),
        ] {
            settings.insert(k.into(), v);
        }
        let mut entry = Entry {
            id,
            time: report::timestamp(std::time::SystemTime::now()),
            settings,
            outcome: "started".into(),
            report: None,
            changes: Vec::new(),
        };
        if let Some(last) = history(root).iter().find(|e| e.outcome == "clean") {
            entry.changes = difference(last, &entry);
        }
        let context = (|| {
            if super::installed(root) == super::Installed::No {
                return None;
            }
            let path = dir(launch_root).join(CONTEXT_FILE);
            let original = fs::read(&path).ok()?;
            if !original.starts_with(b"writer\t") {
                return None;
            }
            let mut written = original.clone();
            written.extend_from_slice(format!("launch\t{line}\r\n").as_bytes());
            atomic::write(&path, &written).ok()?;
            Some((path, original, written))
        })();
        report::log(&format!(
            "launch settings: {line} level={} spawn={} edits={edits}",
            entry.settings["level"], entry.settings["spawn"]
        ));
        let out = Self {
            root: root.to_owned(),
            entry,
            context,
        };
        out.save();
        Some(out)
    }

    fn save(&self) {
        let Some(path) = location(&self.root) else {
            return;
        };
        let mut list = history(&self.root);
        list.retain(|e| e.id != self.entry.id);
        list.insert(0, self.entry.clone());
        list.truncate(32);
        if let Ok(bytes) = serde_json::to_vec(&list) {
            let _ = atomic::write(&path, &bytes);
        }
    }

    pub fn finish(mut self, clean: bool, started: bool) {
        self.entry.outcome = if !started {
            "failed"
        } else if clean {
            "clean"
        } else {
            "exited"
        }
        .into();
        if let Some(r) = super::last(&self.root)
            && let Ok(text) = fs::read_to_string(&r.path)
            && let Some(report) = Report::parse(&text)
            && belongs(&report, &self.entry.id)
        {
            self.entry.settings.insert(
                "cmd.txt (ASI)".into(),
                observed_mode(&report).unwrap_or("unknown").into(),
            );
            self.entry.outcome = "crash".into();
            self.entry.report = Some(r.name);
        }
        self.save();
    }
}

fn belongs(report: &Report, id: &str) -> bool {
    let needle = format!("id={id}");
    report
        .values("mods", "launch")
        .any(|s| s.split_ascii_whitespace().any(|w| w == needle))
}

impl Drop for Trace {
    fn drop(&mut self) {
        if let Some((path, previous, ours)) = &self.context
            && fs::read(path).ok().as_ref() == Some(ours)
        {
            let _ = atomic::write(path, previous);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_options_do_not_imply_a_menu_launch() {
        let d = tempfile::tempdir().unwrap();
        let mut o = StartOptions::default();
        assert_eq!(mode(d.path(), &o, false), ("menu", "none"));
        fs::write(d.path().join(CMD_FILE), "-stream gf2 queens").unwrap();
        assert_eq!(mode(d.path(), &o, false), ("unknown", "external"));
        o.streams.push("gf2/queens".into());
        assert_eq!(mode(d.path(), &o, true), ("level", "redirect"));
        o.spawn = Some("abc".into());
        assert_eq!(mode(d.path(), &o, false), ("point", "toolkit"));
    }
    #[test]
    fn a_stale_report_cannot_decide_the_outcome() {
        let text = "doctor_crash 1.9.0 on PC 1.0.789.0\n[mods]\nlaunch: id=abc mode=menu";
        let report = Report::parse(text).unwrap();
        assert!(belongs(&report, "abc"));
        assert!(!belongs(&report, "ab"));
        assert!(!belongs(&report, "old"));
        assert_eq!(observed_mode(&report), None);
        for (cmd, expected) in [
            ("(none in the game folder when the game started)", None),
            ("-stream gf2 queens", Some("level")),
            ("-stream gf2 queens -playerspawn X", Some("point")),
        ] {
            let report = Report::parse(&format!("{text}\n[game]\ncmd.txt: {cmd}")).unwrap();
            assert_eq!(observed_mode(&report), expected);
        }
    }

    #[test]
    fn cancelled_launch_restores_only_the_context_it_wrote() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(CONTEXT_FILE);
        for (current, expected) in [("ours", "before"), ("updated", "updated")] {
            let guard = Trace {
                root: d.path().to_owned(),
                entry: Entry {
                    id: "test".into(),
                    time: String::new(),
                    settings: BTreeMap::new(),
                    outcome: "started".into(),
                    report: None,
                    changes: vec![],
                },
                context: Some((path.clone(), b"before".to_vec(), b"ours".to_vec())),
            };
            fs::write(&path, current).unwrap();
            drop(guard);
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        }
    }
}
