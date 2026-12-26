//! Ghosts for the template placement dialog. A model that is not already
//! loaded is shown as a marker. This does not load or edit any resource.
use super::{LevelView, MARKER_KEY, RowMatrix, loader::Part, scene};
use crate::render::Instance;
use doctor_toolkit::{level::compose, resource::simgroup::SimGroup};

#[derive(Default)]
pub(super) struct Preview {
    poses: Vec<(Option<u32>, RowMatrix)>,
    frame: u64,
    selection: u64,
    revision: u64,
}

impl LevelView {
    pub(crate) fn preview_template(&mut self, group: &SimGroup, at: [f32; 3]) {
        let poses = group
            .objects
            .iter()
            .filter_map(|o| {
                let mut m = group.transform(o)?;
                for (p, offset) in m[3][..3].iter_mut().zip(at) {
                    *p += offset;
                }
                m.iter()
                    .flatten()
                    .all(|n| n.is_finite())
                    .then(|| (group.model(o), m))
            })
            .collect::<Vec<_>>();
        if self.template.poses != poses {
            self.refill = true;
            self.ctx.request_repaint();
        }
        self.template = Preview {
            poses,
            frame: self.ctx.cumulative_frame_nr(),
            selection: self.selection_serial,
            revision: self.revision,
        };
    }

    pub(crate) fn clear_template(&mut self) {
        if !self.template.poses.is_empty() {
            self.template.poses.clear();
            self.refill = true;
            self.ctx.request_repaint();
        }
    }

    pub(super) fn expire_template(&mut self) {
        if self.selection_serial != self.template.selection
            || self.template.revision != self.revision
            || self
                .ctx
                .cumulative_frame_nr()
                .saturating_sub(self.template.frame)
                > 1
            || self.side == super::Side::Game
        {
            self.clear_template();
        }
    }

    pub(super) fn add_template(&mut self) {
        let Some(level) = &self.level else {
            return;
        };
        let tint = [0.35, 1.3, 1.45, 1.];
        for &(model, at) in &self.template.poses {
            let before = self.scene.instances.len();
            if let Some(model) = model.and_then(|id| level.models.get(&id)) {
                for piece in &model.desc.pieces {
                    if piece.lod.is_some_and(|lod| lod[0] > 0.) {
                        continue;
                    }
                    let mesh = self.parts.key(Part::Mesh(piece.mesh));
                    if self.spheres.contains_key(&mesh) {
                        self.scene.instances.push(Instance {
                            mesh,
                            transform: scene::flatten(&compose(&piece.matrix, &at)),
                            tint,
                        });
                    }
                }
            }
            if self.scene.instances.len() == before {
                self.scene.instances.push(Instance {
                    mesh: MARKER_KEY,
                    transform: scene::flatten(&at),
                    tint,
                });
            }
        }
    }
}
