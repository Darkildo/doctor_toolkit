//! The window that asks what a new node says: words in every language, a
//! speech event of the game, options, a variable.

use std::collections::BTreeMap;
use std::path::PathBuf;

use doctor_toolkit::dialogue::edit::{
    OptionText, Place, Speech, Texts, TreeEdit, ValueText, Voices,
};
use doctor_toolkit::dialogue::variables;
use doctor_toolkit::resource::dlg::PLAYER_OPTIONS;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::Color32;

use super::{DialogueView, Edit, variable_combo};

/// The kinds of nodes that can be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    Line,
    Choice,
    Condition,
    Set,
    Flag,
    /// One more option of a choice: not a node, but asked for the same way.
    Option,
}

impl What {
    pub const ALL: [What; 5] = [
        What::Line,
        What::Choice,
        What::Condition,
        What::Set,
        What::Flag,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Line => "dialogue.new_line",
            Self::Choice => "dialogue.new_choice",
            Self::Condition => "dialogue.new_condition",
            Self::Set => "dialogue.new_set",
            Self::Flag => "dialogue.new_flag",
            Self::Option => "dialogue.add_option",
        }
    }
}

/// A text for every language, with other texts for some of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TextField {
    pub main: String,
    /// `(language, text)`; an empty one takes the main text.
    pub each: Vec<(String, String)>,
}

impl TextField {
    pub fn is_empty(&self) -> bool {
        self.main.trim().is_empty()
    }

    pub fn texts(&self) -> Texts {
        let each: Vec<_> = self
            .each
            .iter()
            .filter(|(code, text)| code != "en" && !text.trim().is_empty())
            .collect();
        if each.is_empty() {
            return Texts::All(self.main.trim().to_owned());
        }
        let mut map: std::collections::BTreeMap<String, String> = each
            .into_iter()
            .map(|(code, text)| (code.clone(), text.trim().to_owned()))
            .collect();
        map.insert("en".into(), self.main.trim().to_owned());
        Texts::Each(map)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, id: &str, languages: &[String]) {
        ui.vertical(|ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.main)
                    .desired_rows(1)
                    .desired_width(420.0)
                    .hint_text(tr("dialogue.text_hint")),
            );
            egui::CollapsingHeader::new(tr("dialogue.other_languages"))
                .id_salt((id, "languages"))
                .show(ui, |ui| {
                    ui.weak(tr("dialogue.other_languages_hint"));
                    for code in languages.iter().filter(|c| *c != "en") {
                        let k = match self.each.iter().position(|(c, _)| c == code) {
                            Some(k) => k,
                            None => {
                                self.each.push((code.clone(), String::new()));
                                self.each.len() - 1
                            }
                        };
                        ui.horizontal(|ui| {
                            ui.label(code);
                            ui.add(
                                doctor_toolkit_mods::theme::line_edit(&mut self.each[k].1)
                                    .desired_width(380.0)
                                    .hint_text(self.main.trim()),
                            );
                        });
                    }
                });
        });
    }
}

#[derive(Debug, Clone)]
pub(super) struct Form {
    pub what: What,
    /// The branch the new node is put on.
    pub on: Option<Place>,
    /// The choice that gets an option, and where the option leads.
    pub choice: usize,
    pub to: Option<usize>,
    pub speaker: u32,
    /// New words, not a speech event of the game.
    pub new_words: bool,
    pub text: TextField,
    pub event: String,
    pub audio: String,
    /// Recordings of voices of their own, by the id of the chatter set.
    pub recordings: BTreeMap<u32, String>,
    /// Chatter set that gets the new words, asked for when it is not known
    /// who speaks; empty: the voices of all who start the dialogue.
    pub voice: String,
    pub options: Vec<TextField>,
    pub timed: bool,
    pub seconds: f32,
    pub variable: u32,
    pub value: bool,
    pub flag: u32,
    pub error: Option<String>,
}

impl Form {
    pub fn new(what: What, on: Option<Place>) -> Self {
        Self {
            what,
            on,
            choice: 0,
            to: None,
            speaker: 2,
            new_words: true,
            text: TextField::default(),
            event: String::new(),
            audio: String::new(),
            recordings: BTreeMap::new(),
            voice: String::new(),
            options: vec![TextField::default(); 2],
            timed: false,
            seconds: 10.0,
            variable: match what {
                What::Set => variables::RESULTS[0],
                _ => variables::FIRST_FLAG + variables::FLAG_MET,
            },
            value: true,
            flag: variables::FLAG_MET,
            error: None,
        }
    }

    pub fn option(choice: usize, to: Option<usize>) -> Self {
        Self {
            choice,
            to,
            ..Self::new(What::Option, None)
        }
    }

    /// The edit the form asks for; the error says what is missing.
    pub fn edit(&self) -> Result<TreeEdit, String> {
        let name = Some("new".to_owned());
        let on = self.on.clone();
        Ok(match self.what {
            What::Line => {
                let speech = if self.new_words {
                    if self.text.is_empty() {
                        return Err(tr("dialogue.need_text").to_owned());
                    }
                    Speech {
                        say: Some(self.text.texts()),
                        audio: Some(self.audio.trim())
                            .filter(|a| !a.is_empty())
                            .map(PathBuf::from),
                        recordings: self
                            .recordings
                            .iter()
                            .filter(|(_, path)| !path.trim().is_empty())
                            .map(|(id, path)| (format!("{id:08x}"), path.trim().into()))
                            .collect(),
                        ..Default::default()
                    }
                } else {
                    if self.event.trim().is_empty() {
                        return Err(tr("dialogue.need_event").to_owned());
                    }
                    Speech {
                        event: Some(self.event.trim().to_owned()),
                        ..Default::default()
                    }
                };
                TreeEdit::Line {
                    on,
                    speaker: self.speaker,
                    speech,
                    name,
                }
            }
            What::Choice => {
                let options: Vec<OptionText> = self
                    .options
                    .iter()
                    .filter(|o| !o.is_empty())
                    .map(|o| OptionText {
                        text: Some(o.texts()),
                        ..Default::default()
                    })
                    .collect();
                if options.is_empty() {
                    return Err(tr("dialogue.need_option").to_owned());
                }
                TreeEdit::Choice {
                    on,
                    options,
                    seconds: self.timed.then_some(self.seconds),
                    timeout: None,
                    name,
                }
            }
            What::Option => {
                if self.text.is_empty() {
                    return Err(tr("dialogue.need_text").to_owned());
                }
                TreeEdit::Option {
                    choice: self.choice.into(),
                    place: None,
                    option: OptionText {
                        text: Some(self.text.texts()),
                        label: None,
                        to: Some(match self.to {
                            Some(t) => t.into(),
                            None => "end".into(),
                        }),
                    },
                }
            }
            What::Condition => TreeEdit::Condition {
                on,
                variable: self.variable,
                value: ValueText::Bool(self.value),
                then: None,
                name,
            },
            What::Set => TreeEdit::Set {
                on,
                variable: self.variable,
                value: ValueText::Bool(self.value),
                name,
            },
            What::Flag => TreeEdit::Flag {
                on,
                flag: self.flag,
                name,
            },
        })
    }

    pub fn voices(&self) -> Result<Voices, String> {
        let mut out = Voices::new();
        if !self.voice.trim().is_empty() {
            let key = self.voice.trim().parse().map_err(|e| format!("{e}"))?;
            out.insert(self.speaker, vec![key]);
        }
        Ok(out)
    }

    /// Returns whether the node is to be made.
    fn ui(&mut self, ui: &mut egui::Ui, view: &DialogueView) -> bool {
        let languages: Vec<String> = view.languages.iter().map(|(c, _)| c.clone()).collect();
        match self.what {
            What::Line => self.line_ui(ui, view, &languages),
            What::Choice => {
                let mut remove = None;
                for (i, option) in self.options.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(super::place_name(PLAYER_OPTIONS[i]));
                        option.ui(ui, &format!("option {i}"), &languages);
                        if i > 0 && ui.small_button(tr("dialogue.remove_option")).clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.options.remove(i);
                }
                if self.options.len() < PLAYER_OPTIONS.len()
                    && ui.button(tr("dialogue.add_option")).clicked()
                {
                    self.options.push(TextField::default());
                }
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.timed, tr("dialogue.limit_time"));
                    ui.add_enabled(
                        self.timed,
                        egui::DragValue::new(&mut self.seconds).range(1.0..=600.0),
                    );
                });
                ui.weak(tr("dialogue.new_choice_hint"));
            }
            What::Option => {
                self.text.ui(ui, "option", &languages);
                ui.horizontal(|ui| {
                    ui.label(tr("dialogue.target"));
                    let shown = |t: Option<usize>| match t {
                        Some(t) => format!("#{t} {}", view.short_caption(t)),
                        None => tr("dialogue.end").to_owned(),
                    };
                    egui::ComboBox::from_id_salt("option target")
                        .width(320.0)
                        .selected_text(shown(self.to))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.to, None, shown(None));
                            for t in 0..view.dialogue.nodes.len() {
                                ui.selectable_value(&mut self.to, Some(t), shown(Some(t)));
                            }
                        });
                });
            }
            What::Condition | What::Set => {
                let list = if self.what == What::Set {
                    variables::writable_list()
                } else {
                    variables::readable_list()
                };
                ui.horizontal(|ui| {
                    variable_combo(ui, &mut self.variable, list);
                    ui.label("=");
                    ui.selectable_value(&mut self.value, true, tr("dialogue.yes"));
                    ui.selectable_value(&mut self.value, false, tr("dialogue.no"));
                });
                ui.weak(tr(if self.what == What::Set {
                    "dialogue.new_set_hint"
                } else {
                    "dialogue.new_condition_hint"
                }));
            }
            What::Flag => {
                ui.horizontal(|ui| {
                    ui.label(tr("dialogue.flag"));
                    ui.add(egui::DragValue::new(&mut self.flag).range(0..=variables::FLAGS - 1));
                });
                ui.weak(tr("dialogue.new_flag_hint"));
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        ui.button(tr("dialogue.create")).clicked()
    }

    fn line_ui(&mut self, ui: &mut egui::Ui, view: &DialogueView, languages: &[String]) {
        ui.horizontal(|ui| {
            ui.label(tr("dialogue.speaker"));
            ui.radio_value(&mut self.speaker, 2, view.who(2));
            ui.radio_value(&mut self.speaker, 1, view.who(1));
        });
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.new_words, true, tr("dialogue.new_words"));
            ui.radio_value(&mut self.new_words, false, tr("dialogue.game_event"));
        });
        if !self.new_words {
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.event)
                    .desired_width(300.0)
                    .hint_text("F2F_ENJOY_FLIGHT"),
            )
            .on_hover_text(tr("dialogue.event_hint"));
            let hash = super::parse_event(&self.event);
            if !self.event.trim().is_empty() {
                match view.words_of(self.speaker, hash) {
                    Some(text) => {
                        ui.label(format!("“{text}”"));
                    }
                    None if view.catalog.lines(hash).is_empty() => {
                        ui.colored_label(Color32::YELLOW, tr("dialogue.event_unknown"));
                    }
                    None => {}
                }
            }
            return;
        }
        self.text.ui(ui, "line", languages);
        let voices = &view.voices[usize::from(self.speaker != 1)];
        self.recordings
            .retain(|id, _| voices.iter().any(|v| v.id == *id));
        ui.horizontal(|ui| {
            ui.label(tr("dialogue.recording"));
            path_field(ui, &mut self.audio, tr("dialogue.recording_none"));
        });
        if voices.len() > 1 {
            ui.label(trn("dialogue.voices_count", voices.len() as u64, &[]))
                .on_hover_text(tr("dialogue.voices_form_hint"));
            let common = self.audio.trim().to_owned();
            egui::ScrollArea::vertical()
                .id_salt("voices of the form")
                .max_height(180.0)
                .show(ui, |ui| {
                    egui::Grid::new("voices of the form")
                        .striped(true)
                        .show(ui, |ui| {
                            for v in voices {
                                ui.label(v.title()).on_hover_text(v.who.join(", "));
                                let path = self.recordings.entry(v.id).or_default();
                                let hint = match common.as_str() {
                                    "" => tr("dialogue.recording_none"),
                                    path => path,
                                };
                                ui.horizontal(|ui| path_field(ui, path, hint));
                                ui.end_row();
                            }
                        });
                });
        }
        // Nobody known starts it: the user says whose voice it is.
        if voices.is_empty() {
            ui.horizontal(|ui| {
                ui.label(tr("dialogue.voice"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.voice)
                        .desired_width(300.0)
                        .hint_text("gf2/globals_global:chv:…"),
                )
                .on_hover_text(tr("dialogue.voice_hint"));
            });
        }
    }
}

/// A field for the path of a recording, with a button that picks it.
fn path_field(ui: &mut egui::Ui, path: &mut String, hint: &str) {
    ui.add(
        doctor_toolkit_mods::theme::line_edit(path)
            .desired_width(300.0)
            .hint_text(hint),
    );
    if ui.button(tr("wizard.voice.browse")).clicked()
        && let Some(picked) = super::pick_recording()
    {
        *path = picked.display().to_string();
    }
}

impl DialogueView {
    /// The window of the open form.
    pub(super) fn show_form(&mut self, ctx: &egui::Context, edit: &mut Option<Edit>) {
        let Some(mut form) = self.form.take() else {
            return;
        };
        let mut open = true;
        let mut make = false;
        crate::app::theme::window(ctx, tr(form.what.key()))
            .id(egui::Id::unique(("dialogue form", self.dref.stream)))
            .open(&mut open)
            .collapsible(false)
            .default_width(520.0)
            .show(ctx, |ui| make = form.ui(ui, self));
        if !open {
            return;
        }
        if make {
            let label = match form.what {
                What::Option => trf("dialogue.op_add_option", &[("node", &form.choice)]),
                what => trf("dialogue.op_add", &[("what", &tr(what.key()))]),
            };
            let result = form
                .edit()
                .and_then(|change| Ok((change, form.voices()?)))
                .and_then(|(change, voices)| self.try_change(vec![change], label, voices));
            match result {
                Ok(done) => {
                    *edit = Some(done);
                    return;
                }
                Err(error) => form.error = Some(error),
            }
        }
        self.form = Some(form);
    }
}
