//! The look of the editor (stage 52): shared with Open Mod Manager, see
//! [`doctor_toolkit_mods::theme`].

pub use doctor_toolkit_mods::theme::*;

/// Density is independent of OS scaling and zoom. Do not resize the fonts of 3D overlays.
pub fn density(ctx: &egui::Context, compact: bool) {
    use egui::TextStyle::*;
    ctx.all_styles_mut(|style| {
        let body = if compact { 13.0 } else { 14.0 };
        for (role, size) in [
            (Body, body),
            (Button, body),
            (Small, if compact { 10.0 } else { 12.0 }),
            (Heading, 18.0),
        ] {
            if let Some(font) = style.text_styles.get_mut(&role) {
                font.size = size;
            }
        }
        style.spacing.interact_size.y = if compact { 20.0 } else { 24.0 };
        style.spacing.item_spacing = if compact {
            egui::vec2(6.0, 3.0)
        } else {
            egui::vec2(8.0, 4.0)
        };
    });
}

pub fn status_color(ui: &egui::Ui, color: egui::Color32) -> egui::Color32 {
    use crate::changes_view::{APPLIED, CONFLICT, PENDING};
    if ui.visuals().dark_mode {
        return color;
    }
    match color {
        PENDING => egui::Color32::from_rgb(126, 76, 0),
        APPLIED => egui::Color32::from_rgb(20, 99, 49),
        CONFLICT => egui::Color32::from_rgb(158, 32, 31),
        c => c,
    }
}

/// Keep a long value legible even when the inspector is docked narrowly.
pub fn property_row(ui: &mut egui::Ui, name: &str, value: &str) {
    let field = |ui: &mut egui::Ui| {
        ui.add(
            egui::Label::new(egui::RichText::new(value).monospace())
                .selectable(true)
                .wrap(),
        )
        .context_menu(|ui| {
            if ui
                .button(doctor_toolkit_mods::i18n::tr("ux.copy_value"))
                .clicked()
            {
                ui.ctx().copy_text(value.to_owned());
                ui.close();
            }
        });
    };
    if ui.available_width() < 300. {
        ui.add(egui::Label::new(egui::RichText::new(name).weak()).wrap());
        field(ui);
    } else {
        let width = (ui.available_width() * 0.38).min(170.);
        ui.horizontal_top(|ui| {
            ui.allocate_ui(egui::vec2(width, 0.), |ui| {
                ui.set_min_width(width);
                ui.add(egui::Label::new(egui::RichText::new(name).weak()).wrap());
            });
            field(ui);
        });
    }
}
