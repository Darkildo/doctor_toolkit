//! Structured context for the editor log. Only the known project tree may
//! resolve a build diagnostic. Never launch a program named by an error.
use super::*;
use std::io::Read;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum Phase {
    #[default]
    Editor,
    Save,
    Build,
    Check,
    Prepare,
    Apply,
    Archive,
    Launch,
    Wait,
}

impl Phase {
    pub(super) fn label(self) -> &'static str {
        tr(match self {
            Self::Editor => "console.editor",
            Self::Save => "console.save",
            Self::Build => "console.build",
            Self::Check => "console.check",
            Self::Prepare => "console.prepare",
            Self::Apply => "f5.apply",
            Self::Archive => "f5.archive",
            Self::Launch => "console.launch",
            Self::Wait => "f5.process",
        })
    }
}

#[derive(Clone)]
pub(super) struct Target {
    root: PathBuf,
    id: String,
    line: Option<usize>,
    column: Option<usize>,
}

fn number(text: &str, prefix: &str) -> Option<usize> {
    text.rsplit_once(prefix)?
        .1
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
        .filter(|n| *n > 0)
}

impl Target {
    fn parse(root: &Path, text: &str) -> Option<Self> {
        let (id, message) = text.split_once(": ")?;
        if !id.starts_with("src/") && !id.starts_with("shared/")
            || id.contains(['\\', ':'])
            || id.split('/').any(|p| matches!(p, "." | ".." | ""))
        {
            return None;
        }
        Some(Self {
            root: root.into(),
            id: id.into(),
            line: number(message, "line "),
            column: number(message, "column "),
        })
    }

    fn excerpt(&self) -> Option<String> {
        let line = self.line?;
        let root = self.root.canonicalize().ok()?;
        let path = root.join(&self.id).canonicalize().ok()?;
        if !path.starts_with(&root) || !path.is_file() || !self.id.ends_with(".json") {
            return None;
        }
        let mut text = String::new();
        std::fs::File::open(path)
            .ok()?
            .take(4 << 20)
            .read_to_string(&mut text)
            .ok()?;
        let current = text.lines().nth(line.checked_sub(1)?)?;
        let column = self.column.unwrap_or(1);
        let start = column.saturating_sub(65);
        let snippet: String = current.chars().skip(start).take(125).collect();
        Some(format!(
            "{line} · {column}\n{snippet}\n{}▲",
            " ".repeat((column - 1).saturating_sub(start))
        ))
    }
}

#[derive(Default)]
pub(super) struct Filter {
    phase: Option<Phase>,
    errors_only: bool,
    pub(super) jump: Option<(Target, String)>,
}

impl Filter {
    pub(super) fn ui(&mut self, ui: &mut egui::Ui) {
        egui::ComboBox::from_id_salt("console-phase")
            .selected_text(self.phase.map_or(tr("console.all"), Phase::label))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.phase, None, tr("console.all"));
                for phase in [
                    Phase::Editor,
                    Phase::Save,
                    Phase::Build,
                    Phase::Check,
                    Phase::Prepare,
                    Phase::Apply,
                    Phase::Archive,
                    Phase::Launch,
                    Phase::Wait,
                ] {
                    ui.selectable_value(&mut self.phase, Some(phase), phase.label());
                }
            });
        ui.checkbox(&mut self.errors_only, tr("console.errors"));
    }

    pub(super) fn allows(&self, entry: &Entry) -> bool {
        (!self.errors_only || entry.level == Level::Error)
            && self.phase.is_none_or(|phase| phase == entry.phase)
    }
}

/// A shareable summary deliberately has no free text, project paths, source
/// snippets or usernames. Keep the exact local message available on hover.
pub(super) fn summary(rows: &[&Entry]) -> String {
    use std::fmt::Write;
    let mut out = format!(
        "doctor-toolkit {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    );
    for row in rows.iter().rev() {
        let _ = write!(
            out,
            "{} · {} · {}",
            clock(row.time),
            row.phase.label(),
            row.level.label()
        );
        if let Some(t) = &row.target {
            if let Some(ext @ ("json" | "lua" | "toml" | "dds" | "glb" | "txt")) =
                t.id.rsplit_once('.').map(|s| s.1)
            {
                let _ = write!(out, " · {ext}");
            }
            if let Some(line) = t.line {
                let _ = write!(out, " · {line}");
                if let Some(col) = t.column {
                    let _ = write!(out, ":{col}");
                }
            }
        }
        out.push('\n');
    }
    out
}

impl Notes {
    /// Performance rows belong to the log only. Keep the actual error,
    /// cancellation or running message visible in the status bar.
    pub(in crate::app) fn metric(&mut self, phase: Phase, text: String) {
        if !text.is_empty() {
            self.push(Level::Info, &text);
            self.entries.back_mut().unwrap().phase = phase;
        }
    }
}

impl BrowserApp {
    pub(in crate::app) fn log_step(&mut self, phase: Phase, level: Level, text: String) {
        if text.is_empty() {
            return;
        }
        self.notify(level, text);
        self.notes.entries.back_mut().unwrap().phase = phase;
    }

    pub(in crate::app) fn build_message(&mut self, root: &Path, level: Level, message: &str) {
        if message.is_empty() {
            return;
        }
        self.log_step(Phase::Build, level, message.to_owned());
        self.notes.entries.back_mut().unwrap().target = Target::parse(root, message);
    }

    pub(super) fn follow_message(&mut self, target: Target) {
        if self.project_root().as_ref() != Some(&target.root) {
            self.notify(Level::Warning, tr("console.other").into());
            return;
        }
        self.run_task(
            tr("console.locate").into(),
            crate::app::tasks::Touches::Nothing,
            move || {
                let project = doctor_toolkit::project::Project::open(&target.root)?;
                if project.entry(&target.id).is_none() {
                    return Err(doctor_toolkit::Error::InvalidArgument(
                        tr("console.other").into(),
                    ));
                }
                let excerpt = target.excerpt();
                Ok((target, excerpt))
            },
            |app, end| match end {
                crate::app::tasks::Ended::Done((target, excerpt))
                    if app.project_root().as_ref() == Some(&target.root) =>
                {
                    if !app.project_shows(&target.root) {
                        app.project_follow();
                    }
                    app.project_reveal_entry(&target.id);
                    app.open_project_tab();
                    app.notes.console.jump = excerpt.map(|text| (target, text));
                }
                crate::app::tasks::Ended::Failed(error) => app.notify(Level::Warning, error),
                _ => (),
            },
        );
    }

    pub(super) fn console_excerpt(&mut self, ui: &mut egui::Ui) {
        let Some((target, text)) = &self.notes.console.jump else {
            return;
        };
        if self.project_root().as_ref() != Some(&target.root) {
            self.notes.console.jump = None;
            return;
        }
        let mut dismiss = false;
        ui.group(|ui| {
            ui.horizontal(|ui| {
                dismiss = ui.small_button("×").clicked();
                ui.label(egui::RichText::new(&target.id).strong());
            });
            egui::ScrollArea::horizontal()
                .id_salt("console-json")
                .show(ui, |ui| {
                    ui.monospace(text);
                });
        });
        if dismiss {
            self.notes.console.jump = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_project_source_can_be_followed_and_the_summary_omits_free_text() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/name.json"), "{\nprivate key\n}").unwrap();
        let target = Target::parse(root, "src/name.json: invalid at line 2 column 3").unwrap();
        assert!(target.excerpt().unwrap().contains("private key"));
        for bad in [
            "src/../other.json: issue",
            "/var/tmp/a.json: issue",
            "src/a\\b.json: issue",
        ] {
            assert!(Target::parse(root, bad).is_none());
        }
        let entry = Entry {
            time: SystemTime::now(),
            level: Level::Error,
            text: "secret C:\\Users\\doc".into(),
            phase: Phase::Build,
            target: Some(target),
        };
        let out = summary(&[&entry]);
        assert!(out.contains("json · 2:3"));
        for word in ["name", "secret", "doc\\", "private", "Users"] {
            assert!(!out.contains(word));
        }
        let mut filter = Filter {
            phase: Some(Phase::Save),
            ..Default::default()
        };
        assert!(!filter.allows(&entry));
        filter.phase = Some(Phase::Build);
        assert!(filter.allows(&entry));
    }
}
