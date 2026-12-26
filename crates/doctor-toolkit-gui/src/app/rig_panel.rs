//! The skeleton of a file in the windows that import models and animations:
//! what it was recognised as, which joint is which bone of the game, what is
//! folded, with everything to change it and to keep the map in a file. The
//! panel only fills a [`BoneChoice`]; the rules are in
//! `doctor_toolkit::scene::rigmap`. [`GamePose`] shows the model with a clip
//! of the game.

use std::sync::Arc;
use std::time::Instant;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::anim::{BoneTrack, FRAME_RATE};
use doctor_toolkit::resource::rcb::{Rig, Skeleton};
use doctor_toolkit::scene::play::{self, GameClips};
use doctor_toolkit::scene::rigmap::{self, BoneChoice, Pose, RigReport};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::{Color32, RichText};

use crate::model_view::ModelPreview;

#[derive(Default, Clone)]
pub(crate) struct RigPanel {
    pub choice: BoneChoice,
    /// Names of the joints of the file.
    joints: Vec<String>,
    /// Folded joints without weights too.
    all: bool,
    /// Text of the bone search.
    filter: String,
    message: Option<Result<String, String>>,
}

impl RigPanel {
    /// Another file: bones given to joints it does not have are forgotten.
    pub fn read(&mut self, joints: impl Iterator<Item = String>) {
        self.joints = joints.collect();
        let joints = &self.joints;
        self.choice.bones.retain(|j, _| joints.contains(j));
    }

    /// Whether the file has a skeleton to speak of.
    pub fn shown(&self) -> bool {
        self.joints.len() > 1
    }

    /// The controls; returns whether the import has to be worked out again.
    /// `report` is that of the last plan, `pose` whether a model is imported.
    pub fn ui(&mut self, ui: &mut egui::Ui, report: Option<&RigReport>, pose: bool) -> bool {
        if !self.shown() {
            return false;
        }
        let mut changed = false;
        let title = match report {
            Some(r) => {
                let (mapped, folded) = r.counts();
                trf(
                    "rig.title",
                    &[
                        ("name", &r.name),
                        ("bones", &trn("count.bones", mapped as u64, &[])),
                        ("folded", &folded),
                    ],
                )
            }
            None => tr("rig.title_game").to_owned(),
        };
        egui::CollapsingHeader::new(title)
            .id_salt("rig panel")
            // A skeleton the toolkit knows needs no look at every bone.
            .default_open(
                report.is_some_and(|r| rigmap::known_maps().iter().all(|m| m.id != r.map)),
            )
            .show(ui, |ui| {
                changed |= self.map_ui(ui, report);
                if pose {
                    changed |= self.pose_ui(ui, report);
                }
                match &self.message {
                    Some(Ok(text)) => {
                        ui.label(text);
                    }
                    Some(Err(text)) => {
                        ui.colored_label(Color32::LIGHT_RED, text);
                    }
                    None => {}
                }
                changed |= self.joints_ui(ui, report);
            });
        changed
    }

    fn map_ui(&mut self, ui: &mut egui::Ui, report: Option<&RigReport>) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("rig.map"));
            let current = self.choice.map.clone();
            let known = rigmap::known_maps();
            let name = |map: &str| match map {
                "" | "auto" => tr("rig.map_auto").to_owned(),
                "none" => tr("rig.map_none").to_owned(),
                id => known
                    .iter()
                    .find(|m| m.id == id)
                    .map_or_else(|| file_name(id), |m| m.name.clone()),
            };
            egui::ComboBox::from_id_salt("rig map")
                .selected_text(name(&current))
                .width(240.0)
                .show_ui(ui, |ui| {
                    let ids = known.iter().map(|m| m.id.as_str());
                    for id in [""].into_iter().chain(ids).chain(["none"]) {
                        if ui.selectable_label(current == id, name(id)).clicked() {
                            self.choice.map = id.to_owned();
                            self.message = None;
                            changed = true;
                        }
                    }
                });
            if ui
                .button(tr("rig.load"))
                .on_hover_text(tr("rig.load_hint"))
                .clicked()
                && let Some(path) = dialog().pick_file()
            {
                self.choice.map = path.display().to_string();
                self.message = None;
                changed = true;
            }
            if ui
                .add_enabled(report.is_some(), egui::Button::new(tr("rig.save")))
                .on_hover_text(tr("rig.save_hint"))
                .clicked()
                && let Some(report) = report
                && let Some(path) = dialog().set_file_name("bones.toml").save_file()
            {
                self.message = Some(match report.to_file().save(&path) {
                    Ok(()) => Ok(trf("rig.saved", &[("path", &path.display())])),
                    Err(e) => Err(e.to_string()),
                });
            }
            if !self.choice.bones.is_empty()
                && ui
                    .button(tr("rig.reset"))
                    .on_hover_text(tr("rig.reset_hint"))
                    .clicked()
            {
                self.choice.bones.clear();
                changed = true;
            }
        });
        changed
    }

    fn pose_ui(&mut self, ui: &mut egui::Ui, report: Option<&RigReport>) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("rig.pose"));
            for (pose, name, hint) in [
                (Pose::Auto, "rig.pose_auto", "rig.pose_auto_hint"),
                (Pose::Fit, "rig.pose_fit", "rig.pose_fit_hint"),
                (Pose::Keep, "rig.pose_keep", "rig.pose_keep_hint"),
            ] {
                changed |= ui
                    .radio_value(&mut self.choice.pose, pose, tr(name))
                    .on_hover_text(tr(hint))
                    .changed();
            }
        });
        if let Some(r) = report.filter(|r| r.fitted) {
            let mut text = trf("rig.fitted", &[("scale", &format!("{:.4}", r.scale))]);
            if !r.turned.is_empty() {
                text += &format!(" ({})", r.turned);
            }
            ui.label(RichText::new(text).weak());
        }
        changed
    }

    fn joints_ui(&mut self, ui: &mut egui::Ui, report: Option<&RigReport>) -> bool {
        let mut changed = false;
        ui.checkbox(&mut self.all, tr("rig.all"));
        let rows: Vec<(String, String, bool)> = match report {
            Some(r) => r
                .joints
                .iter()
                .filter(|j| self.all || j.bone.is_some() || j.used || j.given)
                .map(|j| {
                    let bone = match &j.bone {
                        Some(b) => b.clone(),
                        None => trf("rig.folded", &[("bones", &j.folded.join(" + "))]),
                    };
                    (j.joint.clone(), bone, j.bone.is_some())
                })
                .collect(),
            None => self
                .joints
                .iter()
                .map(|j| (j.clone(), tr("rig.by_name").to_owned(), true))
                .collect(),
        };
        egui::Grid::new("rig joints")
            .num_columns(2)
            .striped(true)
            .show(ui, |ui| {
                ui.strong(tr("rig.joint"));
                ui.strong(tr("rig.bone"));
                ui.end_row();
                for (joint, bone, mapped) in &rows {
                    let given = self.choice.bones.contains_key(joint);
                    ui.label(joint);
                    let mut text = RichText::new(bone);
                    if given {
                        text = text.color(Color32::LIGHT_BLUE);
                    } else if !mapped {
                        text = text.weak();
                    }
                    egui::ComboBox::from_id_salt(("rig bone", joint))
                        .selected_text(text)
                        .width(240.0)
                        .show_ui(ui, |ui| changed |= self.bone_menu(ui, joint, given));
                    ui.end_row();
                }
            });
        changed
    }

    /// The bones a joint can be given to.
    fn bone_menu(&mut self, ui: &mut egui::Ui, joint: &str, given: bool) -> bool {
        let mut chosen: Option<Option<String>> = None;
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text(tr("rig.find"))
                .desired_width(200.0),
        );
        if ui.selectable_label(!given, tr("rig.by_map")).clicked() {
            chosen = Some(None);
        }
        if ui.selectable_label(false, tr("rig.fold")).clicked() {
            chosen = Some(Some(String::new()));
        }
        let filter = self.filter.trim().to_ascii_lowercase();
        for bone in rigmap::bone_list() {
            if !bone.contains(&filter) {
                continue;
            }
            let on = self.choice.bones.get(joint).is_some_and(|b| b == bone);
            if ui.selectable_label(on, bone).clicked() {
                chosen = Some(Some(bone.to_owned()));
            }
        }
        let Some(chosen) = chosen else { return false };
        match chosen {
            Some(bone) => self.choice.bones.insert(joint.to_owned(), bone),
            None => self.choice.bones.remove(joint),
        };
        self.filter.clear();
        ui.close();
        true
    }
}

fn dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter(tr("rig.files"), &["toml", "json"])
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map_or(path.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// Clips with their names.
type NamedClips = (Arc<GameClips>, Vec<String>);

/// A person of the plan shown with a clip of the game.
#[derive(Default)]
pub(crate) struct GamePose {
    /// The skeleton the model is bound to.
    skeleton: Option<Skeleton>,
    clips: Option<Result<NamedClips, String>>,
    filter: String,
    playing: Option<Playing>,
}

struct Playing {
    clip: usize,
    tracks: Vec<BoneTrack>,
    frames: usize,
    frame: f32,
    shown: Option<usize>,
    paused: bool,
    last: Instant,
}

impl GamePose {
    /// Another plan: the clip goes on with the new model.
    pub fn set(&mut self, skeleton: Option<Skeleton>) {
        self.skeleton = skeleton;
        if let Some(p) = &mut self.playing {
            p.shown = None;
        }
    }

    /// The choice of a clip and its time; poses `preview`.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        game: &GameInstance,
        rigs: &[Rig],
        preview: &mut ModelPreview,
    ) {
        let Some(skeleton) = &self.skeleton else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("rig.show"));
            let current = self.playing.as_ref().map(|p| p.clip);
            let clips = &mut self.clips;
            let names = |clips: &Option<Result<NamedClips, String>>, i: usize| match clips {
                Some(Ok((_, names))) => names[i].clone(),
                _ => String::new(),
            };
            let text = current.map_or(tr("rig.bind_pose").to_owned(), |i| names(clips, i));
            let mut chosen = None;
            let filter = &mut self.filter;
            egui::ComboBox::from_id_salt("rig clip")
                .selected_text(text)
                .width(260.0)
                .show_ui(ui, |ui| {
                    let clips = clips.get_or_insert_with(|| {
                        GameClips::of(game, rigs, skeleton)
                            .map(|c| {
                                let names = c.names();
                                (Arc::new(c), names)
                            })
                            .map_err(|e| e.to_string())
                    });
                    if ui
                        .selectable_label(current.is_none(), tr("rig.bind_pose"))
                        .clicked()
                    {
                        chosen = Some(None);
                    }
                    match clips {
                        Err(e) => {
                            ui.colored_label(Color32::LIGHT_RED, &*e);
                        }
                        Ok((_, names)) => {
                            ui.add(
                                egui::TextEdit::singleline(filter)
                                    .hint_text(tr("rig.find"))
                                    .desired_width(220.0),
                            );
                            let wanted = filter.trim().to_ascii_lowercase();
                            for (i, name) in names
                                .iter()
                                .enumerate()
                                .filter(|(_, n)| n.contains(&wanted))
                                .take(200)
                            {
                                if ui.selectable_label(current == Some(i), name).clicked() {
                                    chosen = Some(Some(i));
                                }
                            }
                        }
                    }
                });
            match (chosen, &self.clips) {
                (Some(None), _) => {
                    self.playing = None;
                    preview.pose(None);
                }
                (Some(Some(clip)), Some(Ok((clips, _)))) => {
                    self.playing = clips.tracks(clip).ok().map(|tracks| Playing {
                        clip,
                        frames: tracks.iter().map(|t| t.rotations.len()).max().unwrap_or(1),
                        tracks,
                        frame: 0.0,
                        shown: None,
                        paused: false,
                        last: Instant::now(),
                    });
                }
                _ => {}
            }
            let Some(p) = &mut self.playing else { return };
            let label = if p.paused { "anim.play" } else { "anim.pause" };
            if ui.button(tr(label)).clicked() {
                p.paused = !p.paused;
            }
            let mut f = p.frame as usize;
            let slider = egui::Slider::new(&mut f, 0..=p.frames.saturating_sub(1));
            if ui.add(slider.text(tr("anim.frame"))).changed() {
                p.frame = f as f32;
                p.paused = true;
            }
        });
        let (Some(p), Some(Ok((clips, _)))) = (&mut self.playing, &self.clips) else {
            return;
        };
        let now = Instant::now();
        if !p.paused {
            p.frame += now.duration_since(p.last).as_secs_f32() * FRAME_RATE;
            p.frame %= p.frames.max(1) as f32;
            ui.ctx().request_repaint();
        }
        p.last = now;
        let frame = p.frame as usize;
        if p.shown != Some(frame) {
            p.shown = Some(frame);
            let mut globals = play::globals(clips.skeleton(), &p.tracks, frame);
            // On the spot: the camera does not follow.
            if let Some([x, z]) = globals.first().map(|m| [m[12], m[14]]) {
                for m in &mut globals {
                    m[12] -= x;
                    m[14] -= z;
                }
            }
            let matrices = play::matrices(skeleton, clips.skeleton(), &globals);
            if !preview.pose(Some(&matrices)) {
                self.playing = None;
            }
        }
    }

    /// Chooses a clip by name, for the screenshots and the tests.
    pub fn choose(&mut self, game: &GameInstance, rigs: &[Rig], name: &str, frame: usize) {
        let Some(skeleton) = &self.skeleton else {
            return;
        };
        let Ok(clips) = GameClips::of(game, rigs, skeleton) else {
            return;
        };
        let names = clips.names();
        if let Some(clip) = names.iter().position(|n| n == name)
            && let Ok(tracks) = clips.tracks(clip)
        {
            self.playing = Some(Playing {
                clip,
                frames: tracks.iter().map(|t| t.rotations.len()).max().unwrap_or(1),
                tracks,
                frame: frame as f32,
                shown: None,
                paused: true,
                last: Instant::now(),
            });
        }
        self.clips = Some(Ok((Arc::new(clips), names)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another file keeps the map and the bones given to joints it has.
    #[test]
    fn another_file_keeps_what_fits() {
        let mut panel = RigPanel::default();
        panel.choice.map = "mixamo".into();
        for joint in ["Hips", "Tail"] {
            panel
                .choice
                .bones
                .insert(joint.into(), "m_pelvis".to_owned());
        }
        panel.read(["Hips", "Spine"].map(str::to_owned).into_iter());
        assert!(panel.shown());
        assert_eq!(panel.choice.map, "mixamo");
        assert_eq!(panel.choice.bones.keys().collect::<Vec<_>>(), ["Hips"]);
        panel.read(std::iter::empty());
        assert!(!panel.shown() && panel.choice.bones.is_empty());
    }

    /// The panel draws with and without a report and asks for nothing itself.
    #[test]
    fn draws_a_report() {
        let person = [
            ("Hips", None),
            ("LeftUpLeg", Some(0)),
            ("RightUpLeg", Some(0)),
        ];
        let mut panel = RigPanel::default();
        panel.read(person.iter().map(|j| j.0.to_owned()));
        let report = RigReport {
            map: "none".into(),
            name: "test".into(),
            joints: person
                .iter()
                .map(|(name, _)| rigmap::JointRow {
                    joint: (*name).to_owned(),
                    bone: None,
                    folded: vec!["m_pelvis".into()],
                    used: true,
                    given: false,
                })
                .collect(),
            fitted: true,
            scale: 0.5,
            turned: String::new(),
        };
        let ctx = egui::Context::default();
        for report in [None, Some(&report)] {
            let mut changed = false;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                changed |= panel.ui(ui, report, true);
            });
            // No renderer takes the font atlas.
            output.textures_delta.clear();
            assert!(!changed);
        }
    }
}
