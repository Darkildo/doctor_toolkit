//! The form every import of a sound uses: the file, its part, loudness, loop
//! and pairs of channels ([`doctor_toolkit::sound_import::SoundOptions`]), and
//! the notes about what the game makes of it.

use std::path::PathBuf;

use doctor_toolkit::sound_import::{Note, SoundOptions, SoundReport};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

/// Sound files the dialogs offer; anything else goes through ffmpeg.
pub(crate) const EXTENSIONS: &[&str] = &[
    "wav", "wave", "flac", "ogg", "mp3", "aif", "aiff", "snu", "m4a",
];

/// Asks for a sound file.
pub(crate) fn pick_file(title: &str, folder: Option<&PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new()
        .set_title(title)
        .add_filter(tr("sound.filter"), EXTENSIONS)
        .add_filter(tr("resource.all_files"), &["*"]);
    if let Some(folder) = folder {
        dialog = dialog.set_directory(folder);
    }
    dialog.pick_file()
}

/// What a form is for: it shows the options that mean something there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Shown {
    /// The sound may loop.
    pub loops: bool,
    /// A part before the loop is possible (streamed sounds).
    pub introduction: bool,
    /// Sounds of four and six channels.
    pub pairs: bool,
    /// There is an old sound to be as loud as.
    pub like: bool,
    /// Silence at the ends may be cut (not of a movie: the picture goes on).
    pub silence: bool,
}

/// How the loop is given.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LoopKind {
    #[default]
    Like,
    None,
    Whole,
    File,
    From,
}

/// The texts of the form.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SoundForm {
    pub start: String,
    pub end: String,
    pub trim_silence: bool,
    pub gain: String,
    /// Empty, `peak`, `like`, `lufs`.
    normalize: &'static str,
    lufs: String,
    fade_in: String,
    fade_out: String,
    loop_kind: LoopKind,
    loop_from: String,
    loop_end: String,
    crossfade: String,
    /// Empty (as the old sound), `same`, `radio`, `first`.
    pairs: &'static str,
    pair_files: [String; 2],
}

/// `12.5` or `1:02.5`; nothing for an empty text.
fn seconds(text: &str, what: &str) -> Result<Option<f64>, String> {
    let text = text.trim().replace(',', ".");
    if text.is_empty() {
        return Ok(None);
    }
    let parsed = match text.split_once(':') {
        Some((m, s)) => m
            .parse::<f64>()
            .ok()
            .zip(s.parse::<f64>().ok())
            .map(|(m, s)| m * 60.0 + s),
        None => text.parse::<f64>().ok(),
    };
    parsed
        .map(Some)
        .ok_or_else(|| trf("sounds.bad_number", &[("what", &what), ("text", &text)]))
}

impl SoundForm {
    /// The options as the library takes them.
    pub fn options(&self, shown: Shown) -> Result<SoundOptions, String> {
        let normalize = match self.normalize {
            "" => None,
            "lufs" => {
                let value = seconds(&self.lufs, tr("sound_form.lufs"))?;
                Some(value.unwrap_or(-16.0).to_string())
            }
            other => Some(other.to_owned()),
        };
        let mut out = SoundOptions {
            start: seconds(&self.start, tr("sound_form.start"))?,
            end: seconds(&self.end, tr("sound_form.end"))?,
            trim_silence: self.trim_silence && shown.silence,
            gain: seconds(&self.gain, tr("sound_form.gain"))?,
            normalize,
            fade_in: seconds(&self.fade_in, tr("sound_form.fade_in"))?,
            fade_out: seconds(&self.fade_out, tr("sound_form.fade_out"))?,
            ..SoundOptions::default()
        };
        if shown.loops {
            out.looped = match self.loop_kind {
                LoopKind::Like => None,
                LoopKind::None => Some("none".to_owned()),
                LoopKind::Whole => Some("whole".to_owned()),
                LoopKind::File => Some("file".to_owned()),
                LoopKind::From => {
                    let from = seconds(&self.loop_from, tr("sound_form.loop_from"))?;
                    Some(from.unwrap_or(0.0).to_string())
                }
            };
            if self.loop_kind != LoopKind::None {
                out.loop_end = seconds(&self.loop_end, tr("sound_form.loop_end"))?;
                out.crossfade = seconds(&self.crossfade, tr("sound_form.crossfade"))?;
            }
        }
        if shown.pairs {
            out.pairs = (!self.pairs.is_empty()).then(|| self.pairs.to_owned());
            out.pair_files = self
                .pair_files
                .iter()
                .filter(|f| !f.trim().is_empty())
                .map(|f| PathBuf::from(f.trim()))
                .collect();
        }
        Ok(out)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, id: &str, shown: Shown) {
        let number = |ui: &mut egui::Ui, text: &mut String, hint: &str| {
            ui.add(
                doctor_toolkit_mods::theme::line_edit(text)
                    .desired_width(70.0)
                    .hint_text(hint),
            );
        };
        egui::Grid::new((id, "sound-form"))
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(tr("sound_form.part"))
                    .on_hover_text(tr("sound_form.part_hint"));
                ui.horizontal(|ui| {
                    ui.label(tr("sound_form.start"));
                    number(ui, &mut self.start, "0:00");
                    ui.label(tr("sound_form.end"));
                    number(ui, &mut self.end, "");
                    if shown.silence {
                        ui.checkbox(&mut self.trim_silence, tr("sound_form.trim_silence"));
                    }
                });
                ui.end_row();

                ui.label(tr("sound_form.loudness"));
                ui.horizontal(|ui| {
                    let kinds = [
                        ("", "sound_form.as_recorded"),
                        ("like", "sound_form.like"),
                        ("peak", "sound_form.peak"),
                        ("lufs", "sound_form.to_lufs"),
                    ];
                    let current = kinds.iter().find(|k| k.0 == self.normalize);
                    egui::ComboBox::from_id_salt((id, "normalize"))
                        .selected_text(tr(current.map_or("sound_form.as_recorded", |k| k.1)))
                        .show_ui(ui, |ui| {
                            for (value, key) in kinds {
                                if value != "like" || shown.like {
                                    ui.selectable_value(&mut self.normalize, value, tr(key));
                                }
                            }
                        });
                    if self.normalize == "lufs" {
                        number(ui, &mut self.lufs, "-16");
                    }
                    ui.label(tr("sound_form.gain"));
                    number(ui, &mut self.gain, "0");
                });
                ui.end_row();

                ui.label(tr("sound_form.fades"));
                ui.horizontal(|ui| {
                    ui.label(tr("sound_form.fade_in"));
                    number(ui, &mut self.fade_in, "0");
                    ui.label(tr("sound_form.fade_out"));
                    number(ui, &mut self.fade_out, "0");
                });
                ui.end_row();

                if shown.loops {
                    self.loop_ui(ui, id, shown, &number);
                }
                if shown.pairs {
                    self.pairs_ui(ui, id);
                }
            });
    }

    fn loop_ui(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        shown: Shown,
        number: &dyn Fn(&mut egui::Ui, &mut String, &str),
    ) {
        ui.label(tr("sound_form.loop"))
            .on_hover_text(tr("sound_form.loop_hint"));
        ui.horizontal(|ui| {
            let kinds = [
                (LoopKind::Like, "sound_form.loop_like"),
                (LoopKind::None, "sound_form.loop_none"),
                (LoopKind::Whole, "sound_form.loop_whole"),
                (LoopKind::File, "sound_form.loop_file"),
                (LoopKind::From, "sound_form.loop_at"),
            ];
            let current = kinds.iter().find(|k| k.0 == self.loop_kind);
            egui::ComboBox::from_id_salt((id, "loop"))
                .selected_text(tr(current.map_or("sound_form.loop_like", |k| k.1)))
                .show_ui(ui, |ui| {
                    for (value, key) in kinds {
                        if value != LoopKind::From || shown.introduction {
                            ui.selectable_value(&mut self.loop_kind, value, tr(key));
                        }
                    }
                });
            if self.loop_kind == LoopKind::From {
                number(ui, &mut self.loop_from, "0:00");
            }
            if self.loop_kind != LoopKind::None {
                ui.label(tr("sound_form.loop_end"));
                number(ui, &mut self.loop_end, "");
                ui.label(tr("sound_form.crossfade"))
                    .on_hover_text(tr("sound_form.crossfade_hint"));
                number(ui, &mut self.crossfade, "0");
            }
        });
        ui.end_row();
    }

    fn pairs_ui(&mut self, ui: &mut egui::Ui, id: &str) {
        ui.label(tr("sound_form.pairs"))
            .on_hover_text(tr("sound_form.pairs_hint"));
        ui.vertical(|ui| {
            let kinds = [
                ("", "sound_form.pairs_auto"),
                ("same", "sound_form.pairs_same"),
                ("radio", "sound_form.pairs_radio"),
                ("first", "sound_form.pairs_first"),
            ];
            let current = kinds.iter().find(|k| k.0 == self.pairs);
            egui::ComboBox::from_id_salt((id, "pairs"))
                .selected_text(tr(current.map_or("sound_form.pairs_auto", |k| k.1)))
                .show_ui(ui, |ui| {
                    for (value, key) in kinds {
                        ui.selectable_value(&mut self.pairs, value, tr(key));
                    }
                });
            for (n, file) in self.pair_files.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(trf("sound_form.pair_n", &[("n", &(n + 2))]));
                    ui.add(doctor_toolkit_mods::theme::line_edit(file).desired_width(260.0));
                    if ui.small_button("…").clicked()
                        && let Some(path) = pick_file(tr("sound_form.pairs"), None)
                    {
                        *file = path.display().to_string();
                    }
                });
            }
        });
        ui.end_row();
    }
}

/// A note in the language of the interface.
pub(crate) fn note_text(note: &Note) -> String {
    let [a, b] = note.values();
    trf(
        &format!("sound_note.{}", note.id()),
        &[("a", &a), ("b", &b)],
    )
}

pub(crate) fn notes_ui(ui: &mut egui::Ui, notes: &[Note]) {
    for note in notes {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(ui.visuals().warn_fg_color, "•");
            ui.label(note_text(note));
        });
    }
}

/// What became of a file, in one line.
pub(crate) fn report_text(report: &SoundReport) -> String {
    let mut out = trf(
        "sound_form.report",
        &[
            ("format", &report.format),
            ("seconds", &format!("{:.2}", report.seconds)),
            ("rate", &report.sample_rate),
            ("channels", &report.channels),
        ],
    );
    if let Some(start) = report.loop_start {
        out.push_str(&trf(
            "sound_form.report_loop",
            &[("start", &format!("{start:.2}"))],
        ));
    }
    if let Some(l) = report.loudness {
        out.push_str(&trf(
            "sound_form.report_loudness",
            &[("lufs", &format!("{l:.1}"))],
        ));
    }
    if let Some(l) = report.old_loudness {
        out.push_str(&trf(
            "sound_form.report_was",
            &[("lufs", &format!("{l:.1}"))],
        ));
    }
    out
}

/// The line with the report and the notes under a form.
pub(crate) fn outcome_ui(ui: &mut egui::Ui, report: &SoundReport, notes: &[Note]) {
    ui.label(RichText::new(report_text(report)).strong());
    notes_ui(ui, notes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_gives_the_options_that_are_shown() {
        let all = Shown {
            loops: true,
            introduction: true,
            pairs: true,
            like: true,
            silence: true,
        };
        let mut form = SoundForm {
            start: "1:02,5".into(),
            loop_kind: LoopKind::From,
            loop_from: "2".into(),
            pairs: "radio",
            normalize: "lufs",
            ..SoundForm::default()
        };
        let o = form.options(all).unwrap();
        assert_eq!(o.start, Some(62.5));
        assert_eq!(o.looped.as_deref(), Some("2"));
        assert_eq!(o.pairs.as_deref(), Some("radio"));
        assert_eq!(o.normalize.as_deref(), Some("-16"));
        let o = form.options(Shown::default()).unwrap();
        assert_eq!((o.looped, o.pairs), (None, None));
        form.end = "soon".into();
        assert!(form.options(all).is_err());
        assert_eq!(
            SoundForm::default().options(all).unwrap(),
            SoundOptions::default()
        );
    }

    #[test]
    fn every_note_has_its_text() {
        let notes = [
            Note::SourceClipped(3),
            Note::Clipped(3),
            Note::LessGain(2.0),
            Note::Silent,
            Note::LoudnessDiffers(9.0),
            Note::LoudnessDiffers(-9.0),
            Note::HighsLost(16_000),
            Note::PairsSame(4),
            Note::PairsRadio,
            Note::MixedDown(6, 2),
            Note::LoopLost,
            Note::LoopNew,
            Note::FileLoop(1.0, 2.0),
            Note::FileLoopUnused(1.0, 2.0),
            Note::Seam,
            Note::LongInBank(40.0, 900),
            Note::UnusualRate(48_000),
        ];
        for note in &notes {
            let text = note_text(note);
            assert!(!text.starts_with("sound_note."), "{text}");
            assert!(!text.contains('{'), "{text}");
        }
    }
}
