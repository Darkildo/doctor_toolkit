//! The level with the edits of the workspace or as the game has it, and
//! where an edited object was: the button "With my edits" of the bar, the
//! notice under it, the ghost of the original of a selected object.

use doctor_toolkit::level::{Side, compose};
use doctor_toolkit_mods::i18n::tr;
use egui::{Color32, Rect, RichText, Vec2};

use super::loader::Part;
use super::{LevelAction, LevelView, Mark, ObjRef, scene};
use crate::render::Instance;

/// Tint of the original of an object that was moved or got another model.
///
/// Alpha above one: the mark is drawn over the game's own lighting too.
const BEFORE_TINT: [f32; 4] = [1.5, 0.75, 0.4, 2.0];

impl LevelAction {
    /// Whether the action changes the workspace: not while the view shows
    /// the level as the game has it.
    pub fn is_edit(&self) -> bool {
        !matches!(
            self,
            Self::StartWizard { .. }
                | Self::ShowLogic { .. }
                | Self::PlayHere { .. }
                | Self::LiveTeleport { .. }
                | Self::LiveCamera(_)
                | Self::LiveObject(_)
                | Self::OpenResource { .. }
                | Self::AskPeople { .. }
                | Self::ShowZones
                | Self::ShowInOutliner
                | Self::Cutscene(_)
        )
    }
}

impl LevelView {
    /// The object's original packet values, matched by GUID even after
    /// preceding objects have been removed from the group.
    pub(crate) fn original_object(
        &self,
        r: ObjRef,
    ) -> Option<(&doctor_toolkit::resource::simgroup::SimGroup, usize)> {
        let group = &self.level.as_ref()?.groups.get(r.group)?.group;
        let guid = group.objects.get(r.object)?.guid;
        if !self
            .level
            .as_ref()?
            .source
            .overrides
            .is_group_changed(self.level.as_ref()?.groups[r.group].location)
        {
            return Some((group, r.object));
        }
        let original = self.originals.get(&r.group)?.as_ref()?;
        let i = original.objects.iter().position(|o| o.guid == guid)?;
        Some((original, i))
    }

    /// Which side is shown.
    pub fn side(&self) -> Side {
        self.side
    }

    /// Shows the level with the edits of the workspace or as the game has
    /// it. The camera and the selection stay; only what differs is loaded.
    pub fn show_side(&mut self, side: Side) {
        if self.side != side {
            self.side = side;
            self.access.invalidate();
            self.drag = None;
            self.preview.clear();
            self.show_edits(None);
        }
    }

    /// Whether the workspace changes anything the level shows.
    pub(super) fn has_edits(&self) -> bool {
        !self.sides.edited.is_empty() || self.overlays.options.zones && self.overlays.grids.edited
    }

    /// The button of the bar.
    pub(super) fn side_button(&mut self, ui: &mut egui::Ui) {
        use crate::app::theme::{Tone, tool_button};
        let game = self.side == Side::Game;
        if !game && !self.has_edits() {
            return;
        }
        let label = tr(if game {
            "view.as_game"
        } else {
            "view.my_edits"
        });
        if tool_button(ui, None, label, game, Tone::Flat)
            .on_hover_text(tr("view.side_hint"))
            .clicked()
        {
            self.show_side(if game { Side::Edited } else { Side::Game });
        }
    }

    /// Says over the scene that it is not what the workspace has.
    pub(super) fn side_notice(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if self.side != Side::Game {
            return;
        }
        let area = Rect::from_min_size(
            rect.left_top() + Vec2::new(6.0, 38.0),
            Vec2::new((rect.width() - 12.0).max(1.0), 26.0),
        );
        let mut back = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(120, 70, 20, 220))
                .corner_radius(4)
                .inner_margin(egui::Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("view.as_game_notice")).color(Color32::WHITE));
                        back = ui.small_button(tr("view.show_my_edits")).clicked();
                    });
                });
        });
        if back {
            self.show_side(Side::Edited);
        }
    }

    /// The originals of the selected objects the workspace moved or gave
    /// another model, where the game has them.
    pub(super) fn add_originals(&mut self) {
        if !self.show_before || self.side == Side::Game {
            return;
        }
        let Some(level) = &self.level else { return };
        let mut ghosts = Vec::new();
        for &r in &self.filter.selection {
            if self.marks.get(&r) != Some(&Mark::Edited) {
                continue;
            }
            let Some((transform, model)) = self.original_of(r) else {
                continue;
            };
            let now = &level.groups[r.group].objects[r.object];
            if (Some(transform), model) == (now.transform, now.model) {
                continue;
            }
            let Some(model) = model.and_then(|id| level.models.get(&id)) else {
                continue;
            };
            let meshes = model
                .desc
                .pieces
                .iter()
                .filter(|p| p.lod.is_none_or(|[near, _]| near <= 0.0))
                .map(|p| (Part::Mesh(p.mesh), p.matrix));
            let trees = model
                .desc
                .trees
                .iter()
                .map(|t| (Part::Tree(t.resource), t.matrix));
            for (part, matrix) in meshes.chain(trees) {
                ghosts.push(Instance {
                    mesh: self.parts.key(part),
                    transform: scene::flatten(&compose(&matrix, &transform)),
                    tint: BEFORE_TINT,
                });
            }
        }
        self.scene.instances.extend(ghosts);
    }

    /// Transform and model an edited object has in the game.
    pub(crate) fn original_of(
        &self,
        r: ObjRef,
    ) -> Option<(doctor_toolkit::level::RowMatrix, Option<u32>)> {
        let group = self.level.as_ref()?.groups.get(r.group)?;
        let guid = group.objects.get(r.object)?.guid;
        let original = self.originals.get(&r.group)?.as_ref()?;
        let object = original.objects.iter().find(|o| o.guid == guid)?;
        // Same implicit placement as LevelGroup::new, without copying all packets.
        let matrix = original.transform(object).or_else(|| {
            object
                .packets
                .iter()
                .any(|&p| {
                    original.packets[p].class.0
                        == doctor_toolkit::resource::simgroup::CLASS_SYSTEM_COMMANDS
                })
                .then_some(doctor_toolkit::level::IDENTITY)
        })?;
        Some((matrix, original.model(object)))
    }
}
