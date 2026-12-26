//! Shape keys (morph targets) of a model in the viewer: a slider each. The
//! game sets the weights once, when it makes a character, so there is
//! nothing to play here; the sliders show what the names of a parts database
//! and of the family editor do to the mesh.

use std::sync::Arc;

use doctor_toolkit::resource::mesh::Model;
use doctor_toolkit::resource::names::morph_name;
use doctor_toolkit_mods::i18n::{tr, trf};

use crate::render::{MeshData, MeshKey};

/// The weights the game's own data has go about this far.
const RANGE: std::ops::RangeInclusive<f32> = -1.0..=2.0;

struct ShapeKey {
    name: String,
    weight: f32,
    /// Vertices of the whole mesh and how far weight 1 moves them.
    moves: Vec<(u32, [f32; 3])>,
}

#[derive(Default)]
pub struct ShapeKeys(Vec<ShapeKey>);

impl ShapeKeys {
    /// The shape keys of a model whose records became the parts of a mesh in
    /// their order.
    pub fn of(model: &Model) -> doctor_toolkit::Result<Self> {
        let mut keys: Vec<ShapeKey> = Vec::new();
        let mut first = 0u32;
        for record in &model.records {
            for morph in model.morphs(record)? {
                let name = morph_name(morph.hash);
                let moves = (morph.deltas.iter()).map(|(v, d)| (first + u32::from(*v), *d));
                match keys.iter_mut().find(|k| k.name == name) {
                    Some(key) => key.moves.extend(moves),
                    None => keys.push(ShapeKey {
                        name,
                        weight: 0.0,
                        moves: moves.collect(),
                    }),
                }
            }
            first += model.vertices(record)?.positions.len() as u32;
        }
        keys.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self(keys))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Sets a weight by name; whether there is such a key.
    pub fn set(&mut self, name: &str, weight: f32) -> bool {
        match self
            .0
            .iter_mut()
            .find(|k| k.name.eq_ignore_ascii_case(name))
        {
            Some(key) => {
                key.weight = weight;
                true
            }
            None => false,
        }
    }

    /// The mesh with the weights. The normals stay, as in the game.
    pub fn shaped(&self, base: &MeshData) -> Arc<MeshData> {
        let mut mesh = base.clone();
        for key in self.0.iter().filter(|k| k.weight != 0.0) {
            for (v, d) in &key.moves {
                if let Some(vertex) = mesh.vertices.get_mut(*v as usize) {
                    for (p, d) in vertex.position.iter_mut().zip(d) {
                        *p += key.weight * d;
                    }
                }
            }
        }
        Arc::new(mesh)
    }

    /// A key for the shaped mesh of a view: the model itself is shared with
    /// the other views.
    pub fn mesh_key(base: MeshKey) -> MeshKey {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        base ^ (NEXT.fetch_add(1, Ordering::Relaxed) << 40) ^ 0x5A5A
    }

    /// The sliders; whether a weight changed.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        egui::CollapsingHeader::new(trf("model.shape_keys", &[("count", &self.0.len())]))
            .id_salt("model shape keys")
            .default_open(self.0.iter().any(|k| k.weight != 0.0))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(tr("model.shape_keys_hint"))
                        .weak()
                        .small(),
                );
                if ui.small_button(tr("model.shape_keys_reset")).clicked() {
                    for key in &mut self.0 {
                        key.weight = 0.0;
                    }
                    changed = true;
                }
                egui::ScrollArea::vertical()
                    .id_salt("model shape keys list")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for key in &mut self.0 {
                            let slider = egui::Slider::new(&mut key.weight, RANGE)
                                .clamping(egui::SliderClamping::Never)
                                .text(&key.name);
                            changed |= ui.add(slider).changed();
                        }
                    });
            });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{MaterialData, Vertex};

    #[test]
    fn a_weight_moves_its_vertices_and_nothing_else() {
        let vertex = Vertex {
            position: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0; 2],
            color: [255; 4],
            joints: [0; 4],
            weights: [255, 0, 0, 0],
            part: 0,
        };
        let mut mesh = MeshData::default();
        let material = MaterialData::default();
        mesh.push_part("head".into(), vec![vertex; 3], &[0, 1, 2], material);
        let mut keys = ShapeKeys(vec![ShapeKey {
            name: "eyesize".into(),
            weight: 0.0,
            moves: vec![(1, [0.5, 0.0, 0.0])],
        }]);
        assert_eq!(*keys.shaped(&mesh), mesh);
        assert!(keys.set("EyeSize", 2.0) && !keys.set("smile", 1.0));
        let shaped = keys.shaped(&mesh);
        let positions: Vec<[f32; 3]> = shaped.vertices.iter().map(|v| v.position).collect();
        assert_eq!(positions, [[0.0; 3], [1.0, 0.0, 0.0], [0.0; 3]]);
        assert_ne!(ShapeKeys::mesh_key(7), ShapeKeys::mesh_key(7));
    }
}
