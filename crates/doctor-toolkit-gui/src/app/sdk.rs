//! SDK tools deliberately stay out of the installation and launch pipeline.
mod sample;
use super::{
    BrowserApp, Level,
    tasks::{Ended, Touches},
};
use doctor_toolkit::mods::native;
use doctor_toolkit_mods::i18n::{tr, trf};
use std::path::{Path, PathBuf};

pub(super) struct Wizard {
    pub(super) open: bool,
    name: String,
    sample: Option<sample::Sample>,
    target: &'static str,
    output: Option<PathBuf>,
    diagnostics: Option<(PathBuf, String, String)>,
    error: Option<String>,
}

impl Default for Wizard {
    fn default() -> Self {
        Self {
            open: false,
            name: "hello_sdk".into(),
            sample: None,
            target: if cfg!(target_env = "msvc") {
                sample::MSVC
            } else {
                sample::GNU
            },
            output: None,
            diagnostics: None,
            error: None,
        }
    }
}

fn last_message(log: &str, name: &str) -> Option<String> {
    let needle = format!("mod {name}.asi: ").to_ascii_lowercase();
    log.lines().rev().find_map(|line| {
        let at = line.to_ascii_lowercase().find(&needle)?;
        if at > 0 && !line.as_bytes()[at - 1].is_ascii_whitespace() {
            return None;
        }
        Some(line[at + needle.len()..].chars().take(500).collect())
    })
}

fn diagnose(root: &Path, name: &str) -> String {
    let host = native::NativeHost::detect(root);
    let mut messages = vec![match host.edition {
        Ok(()) => tr("sdk.edition").to_owned(),
        Err(reason) => trf("sdk.edition_bad", &[("error", &reason)]),
    }];
    let scripts = root.join("scripts");
    for (label, ok) in [
        ("sdk.loader", host.loader.is_some()),
        (
            "sdk.platform",
            scripts.join(native::PLATFORM_FILE).is_file(),
        ),
        (
            "sdk.installed",
            scripts.join(format!("{name}.asi")).is_file(),
        ),
    ] {
        messages.push(format!(
            "{} — {}",
            tr(label),
            tr(if ok { "sdk.yes" } else { "sdk.no" })
        ));
    }
    let log = scripts.join("doctor_platform.log");
    let last = sample::tail(&log)
        .ok()
        .and_then(|text| last_message(&text, name))
        .unwrap_or_else(|| tr("sdk.unknown").into());
    messages.push(trf("sdk.last", &[("result", &last)]));
    messages.join("\n")
}

impl BrowserApp {
    pub(super) fn sdk_panel(&mut self, ui: &mut egui::Ui) {
        if ui.button(tr("sdk.title")).clicked() {
            self.sdk.open = true;
        }
        ui.separator();
    }

    pub(super) fn sdk_window(&mut self, ctx: &egui::Context) {
        if !self.sdk.open {
            return;
        }
        let mut open = true;
        egui::Window::new(tr("sdk.title"))
            .id(egui::Id::unique("native-sdk"))
            .default_width(530.)
            .default_height(420.)
            .default_pos(ctx.content_rect().center() - egui::vec2(265., 210.))
            .vscroll(true)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(trf("sdk.hint", &[("abi", &native::PLATFORM_ABI)]));
                ui.add_space(6.);
                ui.add_enabled_ui(self.job.is_none(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("sdk.name"));
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut self.sdk.name)
                                    .char_limit(64)
                                    .desired_width(200.),
                            )
                            .changed()
                        {
                            self.sdk.sample = None;
                            self.sdk.output = None;
                            self.sdk.error = None;
                            self.sdk.diagnostics = None;
                        }
                    });
                    let valid = native::is_module_name(&format!("{}.asi", self.sdk.name));
                    if !valid {
                        ui.weak(tr("sdk.name_error"));
                    }
                    if ui
                        .add_enabled(valid, egui::Button::new(tr("sdk.create")))
                        .clicked()
                        && let Some(parent) = rfd::FileDialog::new().pick_folder()
                    {
                        let name = self.sdk.name.clone();
                        self.run_task(
                            tr("sdk.create").into(),
                            Touches::Nothing,
                            move || {
                                sample::create(&parent, &name)
                                    .map_err(doctor_toolkit::Error::InvalidArgument)
                            },
                            |app, result| match result {
                                Ended::Done(s) => {
                                    app.sdk.sample = Some(s);
                                    app.sdk.output = None;
                                    app.sdk.error = None;
                                }
                                Ended::Failed(e) => {
                                    app.sdk.error = Some(e);
                                    app.sdk.sample = None;
                                    app.sdk.output = None;
                                }
                                Ended::Cancelled => {}
                            },
                        );
                    }
                    if let Some(sample) = self.sdk.sample.clone() {
                        ui.monospace(sample.dir.display().to_string());
                        ui.weak(tr("sdk.requires"));
                        egui::ComboBox::from_id_salt("sdk-target")
                            .selected_text(self.sdk.target)
                            .show_ui(ui, |ui| {
                                for target in [sample::GNU, sample::MSVC] {
                                    if ui
                                        .selectable_value(&mut self.sdk.target, target, target)
                                        .changed()
                                    {
                                        self.sdk.output = None;
                                    }
                                }
                            });
                        if ui.button(tr("sdk.build")).clicked() {
                            let target = self.sdk.target;
                            self.sdk.output = None;
                            self.sdk.error = None;
                            self.run_task(
                                tr("sdk.build").into(),
                                Touches::Nothing,
                                move || {
                                    sample::build(&sample, target)
                                        .map_err(doctor_toolkit::Error::InvalidArgument)
                                },
                                |app, result| match result {
                                    Ended::Done(path) => {
                                        app.sdk.output = Some(path);
                                        app.notify(Level::Info, tr("sdk.ok").into());
                                    }
                                    Ended::Failed(e) => app.sdk.error = Some(e),
                                    Ended::Cancelled => {}
                                },
                            );
                        }
                    }
                    if let Some(output) = &self.sdk.output {
                        ui.label(tr("sdk.ok"));
                        ui.monospace(output.display().to_string());
                        if ui.small_button(tr("sdk.copy")).clicked() {
                            ui.ctx().copy_text(output.display().to_string());
                        }
                    }
                    if let Some(error) = &self.sdk.error {
                        egui::ScrollArea::vertical()
                            .id_salt("sdk-errors")
                            .max_height(150.)
                            .show(ui, |ui| {
                                ui.colored_label(crate::changes_view::CONFLICT, error);
                            });
                    }
                    ui.add_space(8.);
                    ui.separator();
                    ui.strong(tr("sdk.native"));
                    ui.label(tr("sdk.install"));
                    if let Some(game) = self.disk_game() {
                        let root = game.root().to_path_buf();
                        if let Some((dir, name, text)) = &self.sdk.diagnostics
                            && *dir == root
                            && *name == self.sdk.name
                        {
                            ui.label(text);
                        }
                        if ui
                            .add_enabled(valid, egui::Button::new(tr("sdk.diagnose")))
                            .clicked()
                        {
                            let name = self.sdk.name.clone();
                            self.run_task(
                                tr("sdk.diagnose").into(),
                                Touches::Nothing,
                                move || {
                                    let text = diagnose(&root, &name);
                                    Ok((root, name, text))
                                },
                                |app, result| {
                                    if let Ended::Done(report) = result {
                                        app.sdk.diagnostics = Some(report);
                                    }
                                },
                            );
                        }
                    } else {
                        ui.weak(tr("sdk.disk"));
                    }
                });
                ui.add_space(8.);
                ui.separator();
                ui.strong(tr("sdk.isolated"));
                ui.label(tr("sdk.no_asi"));
                self.diagnostic_button(ui);
            });
        self.sdk.open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_uses_only_the_named_module_and_its_latest_result() {
        let log = "1 mod hello.asi: doctor_mod_init returned 0\n2 mod hello.asi: not called: built for ABI 7\n3 mod hello2.asi: doctor_mod_init returned 0";
        assert!(last_message(log, "HELLO").unwrap().contains("ABI 7"));
        assert!(last_message(log, "other").is_none());
    }
}
