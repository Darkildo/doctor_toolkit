//! The look of the editor (stage 52): shared with Open Mod Manager, see
//! [`doctor_toolkit_mods::theme`].

pub use doctor_toolkit_mods::theme::*;

/// A window of the editor: opens under the toolbar in the middle, not over
/// the menu, and stays where it is moved to.
pub fn window<'a>(ctx: &egui::Context, title: impl Into<egui::WidgetText>) -> egui::Window<'a> {
    let screen = ctx.content_rect();
    egui::Window::new(title.into())
        .pivot(egui::Align2::CENTER_TOP)
        .default_pos(egui::pos2(screen.center().x, screen.top() + 72.0))
}

/// Density is independent of OS scaling and zoom. Do not resize the fonts of 3D overlays.
pub fn density(ctx: &egui::Context, compact: bool) {
    ctx.all_styles_mut(|style| {
        let (body, small) = if compact { (13.0, 10.0) } else { (14.0, 12.0) };
        doctor_toolkit_mods::theme::text_sizes(style, body, small);
        style.spacing.interact_size.y = if compact { 20.0 } else { 24.0 };
        style.spacing.item_spacing = if compact {
            egui::vec2(6.0, 3.0)
        } else {
            egui::vec2(8.0, 4.0)
        };
    });
}

pub fn status_color(ui: &egui::Ui, color: egui::Color32) -> egui::Color32 {
    doctor_toolkit_mods::theme::status(ui, color)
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
