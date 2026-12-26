//! Statistics are sampled on a new render, never on egui repaints of
//! the same texture. Keep timings for the last 120 submitted frames.
use super::{FlyCamera, Item, LevelView, ObjRef};
use doctor_toolkit_mods::i18n::{tr, trf};
use std::collections::{HashSet, VecDeque};

const HISTORY: usize = 120;

#[derive(Default)]
pub(super) struct Frames {
    pub indices: Vec<u32>,
    seen: HashSet<ObjRef>,
    cpu: VecDeque<f64>,
    pub meshes: u64,
    pub textures: usize,
    reference: Option<Reference>,
}

struct Reference {
    camera: FlyCamera,
    size: [u32; 2],
    objects: usize,
    triangles: usize,
    cpu: f64,
}

impl Frames {
    pub fn record(&mut self, items: &[Item], visible: &[usize], ms: f64) {
        self.seen.clear();
        // Cinematic actors appended after the base instances have no
        // corresponding level object. A mesh and its marker count once.
        self.seen.extend(
            self.indices
                .iter()
                .filter_map(|&i| items.get(*visible.get(i as usize)?)?.object),
        );
        if self.cpu.len() == HISTORY {
            self.cpu.pop_front();
        }
        self.cpu.push_back(ms);
    }

    fn p95(&self) -> Option<f64> {
        let mut times = self.cpu.iter().copied().collect::<Vec<_>>();
        times.sort_unstable_by(f64::total_cmp);
        times
            .get((times.len() * 95).div_ceil(100).checked_sub(1)?)
            .copied()
    }
}

impl LevelView {
    pub(super) fn profile_menu(&mut self, ui: &mut egui::Ui) {
        ui.small(tr("frame_stats.hint"));
        let Some(last) = &self.last_render else {
            return;
        };
        if self.frames.cpu.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("frame_stats.pin")).clicked() {
                self.frames.reference = Some(Reference {
                    camera: last.camera,
                    size: last.size,
                    objects: self.frames.seen.len(),
                    triangles: self.stats.triangles,
                    cpu: self.stats.cpu_time.as_secs_f64() * 1000.,
                });
            }
            if self.frames.reference.is_some() && ui.button(tr("frame_stats.clear")).clicked() {
                self.frames.reference = None;
            }
        });
    }

    pub(super) fn profile_text(&self) -> String {
        let Some(p95) = self.frames.p95() else {
            return tr("frame_stats.wait").into();
        };
        let gpu = self.stats.gpu_time.map_or_else(
            || tr("frame_stats.none").to_owned(),
            |time| format!("{:.2}", time.as_secs_f64() * 1000.),
        );
        let mut text = trf(
            "frame_stats.metrics",
            &[
                ("objects", &self.frames.seen.len()),
                ("triangles", &self.stats.triangles),
                ("n", &self.frames.cpu.len()),
                ("cpu", &format!("{p95:.2}")),
                ("gpu", &gpu),
                (
                    "mesh",
                    &format!("{:.1}", self.frames.meshes as f64 / 1048576.),
                ),
                (
                    "textures",
                    &format!("{:.1}", self.frames.textures as f64 / 1048576.),
                ),
            ],
        );
        if let (Some(b), Some(last)) = (&self.frames.reference, &self.last_render) {
            text.push('\n');
            if last.camera == b.camera && last.size == b.size {
                text.push_str(&trf(
                    "frame_stats.diff",
                    &[
                        (
                            "objects",
                            &format!("{:+}", self.frames.seen.len() as i64 - b.objects as i64),
                        ),
                        (
                            "triangles",
                            &format!("{:+}", self.stats.triangles as i64 - b.triangles as i64),
                        ),
                        (
                            "cpu",
                            &format!("{:+.2}", self.stats.cpu_time.as_secs_f64() * 1000. - b.cpu),
                        ),
                    ],
                ));
            } else {
                text.push_str(tr("frame_stats.moved"));
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn percentile_is_bounded_and_excludes_evicted_frames() {
        let mut f = Frames::default();
        assert_eq!(f.p95(), None);
        f.indices.push(999);
        for n in 1..=240 {
            f.record(&[], &[], f64::from(n));
        }
        assert_eq!(f.cpu.len(), 120);
        assert_eq!(f.p95(), Some(234.));
        assert!(f.seen.is_empty());
    }
}
