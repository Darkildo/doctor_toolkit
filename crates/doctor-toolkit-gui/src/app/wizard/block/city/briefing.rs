//! Compact confirmation. Selecting a job changes only the preview.
use super::{
    Draft, Project, Ui,
    campaign::{Editor, titles},
    tr, trf,
};
use doctor_toolkit::mission::Start;
use egui::{Align2, Color32, FontId, Painter, Pos2, Response, RichText, Stroke, vec2};

const GOLD: Color32 = Color32::from_rgb(255, 203, 101);
const INK: Color32 = Color32::from_rgb(28, 35, 44);
const GATE: Color32 = Color32::from_rgb(92, 213, 192);

impl Editor {
    pub(super) fn markers(
        &mut self,
        paint: &Painter,
        response: &Response,
        project: &Project,
        point: impl Fn([f32; 2]) -> Pos2,
    ) {
        let Ok(report) = &self.preview else { return };
        for a in &project.approaches {
            let at = point(a.point);
            let line = vec2(0., -19.);
            paint.arrow(at - line, line, Stroke::new(2.5, GATE));
            let label = if a.gateway.is_empty() {
                tr("wizard.campaign.gate")
            } else {
                &a.gateway
            };
            let text = paint.layout_no_wrap(label.to_string(), FontId::proportional(11.), GATE);
            let rect = egui::Rect::from_center_size(at + vec2(0., 31.), text.size());
            paint.rect_filled(rect.expand(2.), 3., INK);
            paint.galley(rect.min, text, GATE);
        }
        let mut occupied: Vec<Pos2> = vec![];
        for (i, s) in report.missions.iter().enumerate() {
            let Start::Place(p) = s.start else { continue };
            let pos = point([p.position[0], p.position[2]]);
            // The fish market and bank markers are closer than a label width.
            let at = [
                vec2(0., -15.),
                vec2(-16., -15.),
                vec2(20., -7.),
                vec2(0., 15.),
            ]
            .into_iter()
            .map(|d| pos + d)
            .find(|at| {
                response.rect.shrink(10.).contains(*at)
                    && occupied.iter().all(|v| v.distance(*at) > 21.)
            })
            .unwrap_or(pos);
            occupied.push(at);
            let over = response.hover_pos().is_some_and(|p| p.distance(at) < 12.);
            if over && response.clicked() {
                self.focused = i;
            }
            let selected = i == self.focused;
            let bg = if selected {
                GOLD
            } else if over {
                GATE
            } else {
                Color32::WHITE
            };
            paint.line_segment([pos, at], Stroke::new(1.5, bg));
            paint.circle_filled(pos, 2.5, bg);
            paint.circle(
                at,
                if selected { 11. } else { 9. },
                bg,
                Stroke::new(1.5, INK),
            );
            paint.text(
                at,
                Align2::CENTER_CENTER,
                (i + 1).to_string(),
                FontId::proportional(13.),
                INK,
            );
        }
    }

    fn jobs(&mut self, ui: &mut Ui) {
        let Ok(report) = &self.preview else { return };
        if report.missions.is_empty() {
            for shop in &report.businesses {
                ui.label(format!("#{}  {}  ·  ${}", shop.id, shop.name, shop.income));
            }
            return;
        }
        ui.strong(tr("wizard.campaign.orders"));
        let lang = doctor_toolkit_mods::i18n::language();
        egui::Grid::new("order-book")
            .spacing([14., 4.])
            .show(ui, |ui| {
                for (i, m) in report.missions.iter().enumerate() {
                    let title = format!("{}   {}", i + 1, tr(titles(i)));
                    ui.selectable_value(&mut self.focused, i, title);
                    if let Start::Place(p) = m.start {
                        ui.monospace(format!(
                            "X {:>4.0}   Z {:>3.0}",
                            p.position[0], p.position[2]
                        ));
                    }
                    ui.strong(format!("${}", m.reward.money.unwrap_or(0)));
                    ui.end_row();
                }
            });
        if let Some(job) = report.missions.get(self.focused) {
            ui.add_space(4.);
            let goals = job
                .goals
                .iter()
                .map(|g| {
                    g.text
                        .translations
                        .get(lang)
                        .unwrap_or(&g.text.text)
                        .as_str()
                })
                .collect::<Vec<_>>()
                .join(" → ");
            ui.add(egui::Label::new(goals).wrap());
        }
    }
}

impl Draft {
    pub(in super::super) fn briefing(&mut self, ui: &mut Ui) -> bool {
        let Some(p) = &self.report else { return false };
        let Some(editor) = &self.campaign else {
            return false;
        };
        let Ok(report) = &editor.preview else {
            return false;
        };
        let tasks = !report.missions.is_empty();
        let streams = p.blocks.len() + p.approaches.len();
        let status = trf(
            "wizard.campaign.layout",
            &[
                ("blocks", &p.blocks.len()),
                ("homes", &p.buildings),
                ("parking", &p.parking_places),
            ],
        );
        let totals = Editor::totals(report);
        let first = Editor::start_hint(report);
        let (short, warnings): (Vec<_>, Vec<_>) = p
            .warnings
            .iter()
            .filter(|w| {
                // The city by itself only reserves sites. This operation adds the actual owners and venues.
                w.as_str() != "Reserved sites and bank layouts do not create strategy venues."
            })
            .cloned()
            .partition(|w| w.ends_with(": shared edge shorter than 40 m, no junction"));
        let connections = trf(
            "wizard.campaign.connections",
            &[("groups", &p.street_groups), ("short", &short.len())],
        );
        egui::ScrollArea::vertical()
            .id_salt("brooklyn-confirmation")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.heading(tr("wizard.campaign.title"));
                    ui.separator();
                    ui.label(status);
                });
                ui.add(egui::Label::new(totals).wrap());
                ui.add_space(6.);
                if ui.available_width() >= 780. {
                    ui.columns(2, |cols| {
                        self.draw(&mut cols[0], true, false);
                        if let Some(editor) = &mut self.campaign {
                            editor.jobs(&mut cols[1]);
                        }
                    });
                } else {
                    self.draw(ui, true, false);
                    if let Some(editor) = &mut self.campaign {
                        editor.jobs(ui);
                    }
                }
                ui.add_space(4.);
                if let Some(first) = first {
                    ui.add(egui::Label::new(RichText::new(first).strong()).wrap());
                }
                ui.add_space(5.);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr("wizard.campaign.caution"))
                                .color(ui.visuals().warn_fg_color),
                        )
                        .wrap(),
                    );
                    if tasks {
                        ui.add(egui::Label::new(tr("wizard.campaign.rescue")).wrap());
                    }
                });
                ui.small(connections);
                for w in warnings {
                    ui.add(
                        egui::Label::new(RichText::new(w).color(ui.visuals().warn_fg_color)).wrap(),
                    );
                }
                ui.collapsing(trf("wizard.campaign.details", &[("n", &streams)]), |ui| {
                    for edge in short {
                        let pair = edge
                            .split_once(':')
                            .map_or(edge.as_str(), |(pair, _)| pair)
                            .replace(" to ", " ↔ ");
                        ui.label(trf("wizard.campaign.short", &[("pair", &pair)]));
                    }
                    for line in self.overview(false) {
                        ui.add(egui::Label::new(line).wrap());
                    }
                });
                ui.add(egui::Label::new(RichText::new(tr("wizard.summary_hint")).weak()).wrap());
            });
        true
    }
}
