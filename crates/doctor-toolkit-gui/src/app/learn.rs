//! The Learn tab: short lessons whose steps are ticked by what the editor
//! sees done, and the user guide (`docs/guide/`, built in) to read without
//! leaving the editor. A lesson that is under way also has a line at the
//! top of the window ([`BrowserApp::lesson_bar`]), so the next step stays in
//! view while it is done in another tab.

use std::sync::OnceLock;

use doctor_toolkit::kb::Kb;
use doctor_toolkit::kb::search::{Query, search};
use doctor_toolkit::resource::logic::TYPE_SIMGROUP;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::dock::{DockOp, Pane};
use super::knowledge::{Hit, heading_anchor, note_ui, resolve_link};
use super::{BrowserApp, Command, Level};

include!(concat!(env!("OUT_DIR"), "/guide.rs"));

/// The chapters of the guide built into the editor.
pub(crate) fn guide() -> &'static Kb {
    static BASE: OnceLock<Kb> = OnceLock::new();
    BASE.get_or_init(|| Kb::from_texts(GUIDE.iter().copied()))
}

const CONTENTS: &str = "README.md";
const HITS: usize = 40;

/// What a step offers to press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Go {
    Run(Command),
    /// The new project window with the texture example chosen.
    Example,
}

pub(super) struct Step {
    pub id: &'static str,
    pub go: &'static [Go],
    /// Seen done now. Only the current step of the lesson is asked, in order.
    done: fn(&BrowserApp) -> bool,
}

pub(super) struct Lesson {
    pub id: &'static str,
    /// The chapter that tells more, with the start of its heading.
    pub guide: &'static str,
    pub steps: &'static [Step],
}

impl Lesson {
    fn text(&self, part: &str) -> &'static str {
        tr(&format!("learn.{}.{part}", self.id))
    }

    pub fn title(&self) -> &'static str {
        self.text("title")
    }

    /// How long it is, in a few words.
    pub fn time(&self) -> &'static str {
        self.text("time")
    }

    fn step_key(&self, step: &Step) -> String {
        format!("{}.{}", self.id, step.id)
    }

    fn step_title(&self, step: &Step) -> &'static str {
        self.text(step.id)
    }

    fn step_hint(&self, step: &Step) -> &'static str {
        self.text(&format!("{}_hint", step.id))
    }
}

fn edited(app: &BrowserApp) -> bool {
    app.has_project_workspace() && app.workspace.as_ref().is_some_and(|ws| !ws.is_empty())
}

fn in_project(app: &BrowserApp) -> bool {
    app.has_project_workspace()
}

fn has_base(app: &BrowserApp) -> bool {
    app.base.recorded()
}

const GAME: Step = Step {
    id: "game",
    go: &[Go::Run(Command::OpenGame)],
    done: |app| app.game.is_some(),
};

const PROJECT: Step = Step {
    id: "project",
    go: &[Go::Run(Command::ProjectNew), Go::Run(Command::ProjectOpen)],
    done: in_project,
};

pub(super) const LESSONS: &[Lesson] = &[
    Lesson {
        id: "first",
        guide: "19-project.md#Проект в редакторе",
        steps: &[
            GAME,
            PROJECT,
            Step {
                id: "edit",
                go: &[
                    Go::Run(Command::WizardTexts),
                    Go::Run(Command::WizardRetexture),
                    Go::Run(Command::Tasks),
                ],
                done: edited,
            },
            Step {
                id: "play",
                go: &[Go::Run(Command::Play), Go::Run(Command::PlayOptions)],
                done: |app| app.progress.tested.is_some(),
            },
            Step {
                id: "pack",
                go: &[
                    Go::Run(Command::WizardPackage),
                    Go::Run(Command::ProjectInstall),
                ],
                done: |app| app.progress.packaged.is_some() || app.progress.installed.is_some(),
            },
        ],
    },
    Lesson {
        id: "history",
        guide: "05-editing.md",
        steps: &[
            GAME,
            Step {
                id: "example",
                go: &[Go::Example, Go::Run(Command::ProjectOpen)],
                done: edited,
            },
            Step {
                id: "changes",
                go: &[Go::Run(Command::ToggleChanges)],
                done: |app| app.pane_open(&Pane::Changes),
            },
            Step {
                id: "undo",
                go: &[Go::Run(Command::Undo)],
                done: |app| {
                    app.workspace
                        .as_ref()
                        .is_some_and(|ws| ws.redo_label().is_some())
                },
            },
            Step {
                id: "redo",
                go: &[Go::Run(Command::Redo)],
                done: |app| {
                    app.workspace
                        .as_ref()
                        .is_some_and(|ws| ws.head() > 0 && ws.redo_label().is_none())
                },
            },
        ],
    },
    Lesson {
        id: "place",
        guide: "15-wizards.md",
        steps: &[
            GAME,
            PROJECT,
            Step {
                id: "level",
                go: &[Go::Run(Command::LevelEditor)],
                done: |app| app.levels.values().any(|level| level.loaded()),
            },
            Step {
                id: "object",
                go: &[Go::Run(Command::WizardPlace)],
                done: |app| {
                    app.has_project_workspace()
                        && app
                            .workspace
                            .as_ref()
                            .is_some_and(|ws| ws.changes().any(|c| c.key.type_id == TYPE_SIMGROUP))
                },
            },
            Step {
                id: "check",
                go: &[Go::Run(Command::CheckEdits)],
                done: |app| app.pane_open(&Pane::Findings),
            },
        ],
    },
    Lesson {
        id: "base",
        guide: "19-project.md#База",
        steps: &[
            GAME,
            PROJECT,
            Step {
                id: "mods",
                go: &[Go::Run(Command::Mods)],
                done: |app| !app.base.offer.is_empty() || has_base(app),
            },
            Step {
                id: "record",
                go: &[Go::Run(Command::ProjectBaseRecord)],
                done: has_base,
            },
        ],
    },
    Lesson {
        id: "files",
        guide: "19-project.md#Исходники проекта",
        steps: &[
            GAME,
            PROJECT,
            Step {
                id: "edit",
                go: &[Go::Run(Command::Tasks)],
                done: edited,
            },
            Step {
                id: "write",
                go: &[Go::Run(Command::Project)],
                done: |app| app.project_has_sources(),
            },
            Step {
                id: "build",
                go: &[Go::Run(Command::Project)],
                done: |app| app.project_was_built(),
            },
        ],
    },
];

/// What the tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Section {
    #[default]
    Lessons,
    Guide,
}

/// The Learn tab.
#[derive(Default)]
pub(crate) struct Learn {
    pub section: Section,
    /// The lesson shown, an index into [`LESSONS`].
    pub shown: usize,
    pub query: String,
    searched: String,
    pub hits: Vec<Hit>,
    /// The chapter shown, and those shown before it.
    pub page: Option<String>,
    back: Vec<String>,
    /// The start of the anchor of the heading to scroll to.
    seek: Option<String>,
}

impl Learn {
    pub fn search(&mut self, text: &str) {
        self.query = text.to_owned();
        self.searched = text.to_owned();
        let query = Query::new(text);
        self.hits = if query.words.is_empty() {
            Vec::new()
        } else {
            search(guide(), &query, 0, HITS)
                .0
                .into_iter()
                .map(|h| Hit {
                    rel: h.note.rel.clone(),
                    title: h.note.title.replace('`', ""),
                    snippet: h.snippet,
                })
                .collect()
        };
    }

    /// Shows a chapter: `19-project.md`, or with the start of a heading
    /// `19-project.md#База`. `false` when the guide has none.
    pub fn read(&mut self, target: &str) -> bool {
        let (rel, heading) = target.split_once('#').unwrap_or((target, ""));
        if guide().note(rel).is_none() {
            return false;
        }
        if let Some(old) = self.page.replace(rel.to_owned())
            && old != rel
        {
            self.back.push(old);
        }
        self.seek = (!heading.is_empty()).then(|| heading_anchor(heading));
        self.section = Section::Guide;
        true
    }
}

fn request_id() -> egui::Id {
    egui::Id::unique("learn-read-guide")
}

/// A small "More in the guide" link of a window or panel; opens the chapter
/// in the Learn tab.
pub(crate) fn guide_link(ui: &mut egui::Ui, target: &str) {
    if ui
        .link(RichText::new(tr("learn.more")).small())
        .on_hover_text(chapter_title(target))
        .clicked()
    {
        ui.ctx()
            .data_mut(|d| d.insert_temp(request_id(), target.to_owned()));
    }
}

/// The chapter and heading a link in chapter `from` leads to, for
/// [`Learn::read`]; `None` when it leaves the guide.
fn chapter_of(from: &str, target: &str) -> Option<String> {
    if target.starts_with('#') {
        return Some(format!("{from}{target}"));
    }
    let rel = resolve_link(from, target)?;
    guide().note(&rel)?;
    Some(match target.split_once('#') {
        Some((_, heading)) => format!("{rel}#{heading}"),
        None => rel,
    })
}

fn chapter_title(target: &str) -> String {
    let rel = target.split('#').next().unwrap_or(target);
    guide()
        .note(rel)
        .map_or_else(|| rel.to_owned(), |n| n.title.replace('`', ""))
}

impl BrowserApp {
    /// Whether the panel is a tab of the dock now, or an open drawer.
    fn pane_open(&self, pane: &Pane) -> bool {
        self.drawers.open.as_ref() == Some(pane)
            || self
                .dock
                .as_ref()
                .is_some_and(|tree| super::dock::find(tree, |p| p == pane).is_some())
    }

    pub(super) fn open_learn(&mut self) {
        self.dock_ops.push(DockOp::Open(Pane::Learn));
    }

    /// Shows a chapter of the guide in the editor ([`Learn::read`]).
    pub(super) fn read_guide(&mut self, target: &str) {
        if self.learn.read(target) {
            self.open_learn();
        }
    }

    /// Shows the lesson and makes it the one under way.
    pub(super) fn start_lesson(&mut self, id: &str) {
        let Some(n) = LESSONS.iter().position(|l| l.id == id) else {
            return;
        };
        self.learn.shown = n;
        self.learn.section = Section::Lessons;
        let lesson = &LESSONS[n];
        // Gone through before: from the start again.
        if self.lesson_done(lesson) == lesson.steps.len() {
            for step in lesson.steps {
                self.settings.lessons_done.remove(&lesson.step_key(step));
            }
        }
        self.settings.lesson = Some(id.to_owned());
        self.open_learn();
    }

    /// Steps of the lesson done so far.
    pub(super) fn lesson_done(&self, lesson: &Lesson) -> usize {
        lesson
            .steps
            .iter()
            .filter(|s| self.settings.lessons_done.contains(&lesson.step_key(s)))
            .count()
    }

    /// The lesson under way and its next step.
    pub(super) fn current_step(&self) -> Option<(&'static Lesson, &'static Step)> {
        let id = self.settings.lesson.as_deref()?;
        let lesson = LESSONS.iter().find(|l| l.id == id)?;
        let step = lesson
            .steps
            .iter()
            .find(|s| !self.settings.lessons_done.contains(&lesson.step_key(s)))?;
        Some((lesson, step))
    }

    /// Once a frame: ticks the steps of the lesson under way that are done,
    /// in their order, and opens what [`guide_link`] asked for.
    pub(super) fn learn_tick(&mut self, ctx: &egui::Context) {
        let asked: Option<String> = ctx.data_mut(|d| d.remove_temp(request_id()));
        if let Some(target) = asked {
            self.read_guide(&target);
        }
        let mut last = None;
        while let Some((lesson, step)) = self.current_step() {
            if !(step.done)(self) {
                return;
            }
            self.settings.lessons_done.insert(lesson.step_key(step));
            last = Some(lesson);
        }
        if let Some(lesson) = last {
            self.settings.lesson = None;
            self.notify(
                Level::Info,
                trf("learn.finished", &[("name", &lesson.title())]),
            );
        }
    }

    fn go_button(&mut self, ui: &mut egui::Ui, go: Go, main: bool) {
        let (label, enabled) = match go {
            Go::Run(command) => (command.label(), self.enabled(command)),
            Go::Example => (tr("ux.starter"), self.example_ready()),
        };
        let mut button = egui::Button::new(label);
        if main && enabled {
            button = button.fill(ui.visuals().selection.bg_fill);
        }
        let reason = match go {
            Go::Run(command) => self.disabled_reason(command).unwrap_or_default(),
            Go::Example => tr("ux.need_game"),
        };
        if ui
            .add_enabled(enabled, button)
            .on_disabled_hover_text(reason)
            .clicked()
        {
            match go {
                Go::Run(command) => self.pending.push(command),
                Go::Example => self.new_project(super::new_project::Start::Example),
            }
        }
    }

    /// The line at the top of the window about the next step of the lesson
    /// under way; not where the lesson itself is read.
    pub(super) fn lesson_bar(&mut self, ui: &mut egui::Ui) {
        let Some((lesson, step)) = self.current_step() else {
            return;
        };
        let n = self.lesson_done(lesson) + 1;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(
                RichText::new(trf(
                    "learn.bar",
                    &[
                        ("name", &lesson.title()),
                        ("n", &n),
                        ("total", &lesson.steps.len()),
                    ],
                ))
                .weak(),
            );
            ui.label(RichText::new(lesson.step_title(step)).strong())
                .on_hover_text(lesson.step_hint(step));
            if let Some(&go) = step.go.first() {
                self.go_button(ui, go, false);
            }
            if ui.button(tr("learn.open")).clicked() {
                self.learn.shown = LESSONS.iter().position(|l| l.id == lesson.id).unwrap_or(0);
                self.learn.section = Section::Lessons;
                self.open_learn();
            }
            if ui
                .button("×")
                .on_hover_text(tr("learn.stop_hint"))
                .clicked()
            {
                self.settings.lesson = None;
            }
        });
    }

    pub(super) fn learn_pane(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let l = &mut self.learn;
            ui.selectable_value(&mut l.section, Section::Lessons, tr("learn.lessons"));
            ui.selectable_value(&mut l.section, Section::Guide, tr("cmd.guide"));
        });
        ui.separator();
        match self.learn.section {
            Section::Lessons => self.lessons_section(ui),
            Section::Guide => self.guide_section(ui),
        }
    }

    fn lessons_section(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("learn-lessons")
            .resizable(true)
            .default_size(280.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, lesson) in LESSONS.iter().enumerate() {
                        let done = self.lesson_done(lesson);
                        let total = lesson.steps.len();
                        if ui
                            .selectable_label(
                                self.learn.shown == i,
                                RichText::new(lesson.title()).strong(),
                            )
                            .clicked()
                        {
                            self.learn.shown = i;
                        }
                        let state = if done == total {
                            tr("learn.passed").to_owned()
                        } else if done > 0 {
                            trf("learn.progress", &[("n", &done), ("total", &total)])
                        } else {
                            lesson.time().to_owned()
                        };
                        ui.label(RichText::new(state).weak().small());
                        ui.add_space(8.0);
                    }
                });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("lesson")
                .auto_shrink(false)
                .show(ui, |ui| self.lesson_ui(ui, &LESSONS[self.learn.shown]));
        });
    }

    fn lesson_ui(&mut self, ui: &mut egui::Ui, lesson: &'static Lesson) {
        ui.set_max_width(ui.available_width().min(760.0));
        ui.heading(lesson.title());
        ui.label(lesson.text("intro"));
        ui.add_space(8.0);
        let active = self.settings.lesson.as_deref() == Some(lesson.id);
        let done = self.lesson_done(lesson);
        ui.horizontal(|ui| {
            if !active {
                let label = match done {
                    0 => "learn.start",
                    n if n == lesson.steps.len() => "learn.again",
                    _ => "learn.resume",
                };
                if doctor_toolkit_mods::widgets::action_button(
                    ui,
                    true,
                    tr(label),
                    doctor_toolkit_mods::widgets::Prominence::Main,
                )
                .clicked()
                {
                    self.start_lesson(lesson.id);
                }
            }
            guide_link(ui, lesson.guide);
        });
        ui.add_space(8.0);
        let current = self
            .current_step()
            .filter(|(l, _)| l.id == lesson.id)
            .map(|(_, s)| s.id);
        for (i, step) in lesson.steps.iter().enumerate() {
            let done = self.settings.lessons_done.contains(&lesson.step_key(step));
            let now = current == Some(step.id);
            let frame = egui::Frame::group(ui.style());
            let frame = if now {
                frame.stroke(ui.visuals().selection.stroke)
            } else {
                frame
            };
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    super::project::step_mark(ui, i + 1, done);
                    let title = RichText::new(lesson.step_title(step)).size(15.0);
                    ui.label(if done && !now {
                        title.weak()
                    } else {
                        title.strong()
                    });
                });
                if now || (!active && !done) {
                    ui.label(lesson.step_hint(step));
                }
                if now {
                    ui.horizontal_wrapped(|ui| {
                        for (n, &go) in step.go.iter().enumerate() {
                            self.go_button(ui, go, n == 0);
                        }
                        if ui
                            .link(tr("learn.skip"))
                            .on_hover_text(tr("learn.skip_hint"))
                            .clicked()
                        {
                            self.settings.lessons_done.insert(lesson.step_key(step));
                        }
                    });
                }
            });
            ui.add_space(4.0);
        }
    }

    fn guide_section(&mut self, ui: &mut egui::Ui) {
        let mut open: Option<String> = None;
        let mut external: Option<String> = None;
        egui::Panel::left("learn-guide")
            .resizable(true)
            .default_size(280.0)
            .show(ui, |ui| {
                let l = &mut self.learn;
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut l.query)
                        .desired_width(f32::INFINITY)
                        .hint_text(tr("learn.search")),
                );
                if l.searched != l.query {
                    let text = l.query.clone();
                    l.search(&text);
                }
                ui.separator();
                let page = l.page.as_deref().unwrap_or(CONTENTS);
                egui::ScrollArea::vertical()
                    .id_salt("guide-chapters")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        if l.query.trim().is_empty() {
                            if ui
                                .selectable_label(page == CONTENTS, tr("learn.contents"))
                                .clicked()
                            {
                                open = Some(CONTENTS.to_owned());
                            }
                            for note in guide().notes.iter().filter(|n| n.rel != CONTENTS) {
                                let label = egui::Button::selectable(
                                    page == note.rel,
                                    note.title.replace('`', ""),
                                );
                                if ui.add(label.wrap()).clicked() {
                                    open = Some(note.rel.clone());
                                }
                            }
                        } else if l.hits.is_empty() {
                            ui.label(RichText::new(tr("learn.nothing")).weak());
                        }
                        for hit in &l.hits {
                            let label = egui::Button::selectable(
                                page == hit.rel,
                                RichText::new(&hit.title).strong(),
                            );
                            if ui.add(label.wrap()).clicked() {
                                open = Some(hit.rel.clone());
                            }
                            ui.add(
                                egui::Label::new(RichText::new(&hit.snippet).weak().small()).wrap(),
                            );
                            ui.add_space(4.0);
                        }
                    });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            let l = &mut self.learn;
            let rel = l.page.clone().unwrap_or_else(|| CONTENTS.to_owned());
            let Some(note) = guide().note(&rel) else {
                return;
            };
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!l.back.is_empty(), egui::Button::new("<"))
                    .on_hover_text(tr("kb.back"))
                    .clicked()
                    && let Some(previous) = l.back.pop()
                {
                    l.page = Some(previous);
                }
                if ui
                    .button(tr("learn.as_file"))
                    .on_hover_text(tr("learn.as_file_hint"))
                    .clicked()
                {
                    external = Some(rel.clone());
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("guide-page", &note.rel))
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(860.0));
                    if let Some(target) = note_ui(ui, note, &mut l.seek) {
                        match chapter_of(&note.rel, &target) {
                            Some(chapter) => open = Some(chapter),
                            None => external = Some(target),
                        }
                    }
                });
        });
        if let Some(rel) = open {
            self.learn.read(&rel);
        }
        if let Some(target) = external {
            self.open_guide_target(&target);
        }
    }

    /// Opens what a chapter links to outside the guide: a page of the web, or
    /// a file next to the guide on disk.
    fn open_guide_target(&mut self, target: &str) {
        let file = target.split('#').next().unwrap_or(target);
        let path: std::ffi::OsString = if target.contains("://") {
            target.into()
        } else {
            super::shell::guide_path()
                .and_then(|readme| Some(readme.parent()?.join(file)))
                .filter(|path| path.exists())
                .map_or_else(
                    || format!("{}/{file}", super::shell::GUIDE_URL).into(),
                    std::path::PathBuf::into_os_string,
                )
        };
        if let Err(error) = super::shell::open_external(&path) {
            self.notify(
                Level::Error,
                trf(
                    "status.cannot_open",
                    &[("what", &target), ("error", &error)],
                ),
            );
        }
    }
}

#[cfg(test)]
#[path = "learn_tests.rs"]
mod tests;
