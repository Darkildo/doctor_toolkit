//! Rows indicate rank only. Draw edges solely for explicit draft links.
use super::{PLACES, Tree, rank_label};
use doctor_toolkit::save::CORLEONE;
use doctor_toolkit_mods::i18n::tr;
use egui::{Align2, FontId, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

struct Drag(usize);

pub(super) fn show(
    ui: &mut Ui,
    tree: &mut Tree,
    story: Option<u16>,
    selected: &mut Option<usize>,
    target: &mut Option<u32>,
    editable: bool,
) {
    let player = tree.family.0 == CORLEONE;
    let mut rows = Vec::new();
    if player {
        let mut assigned = vec![false; tree.members.len()];
        for places in [&[6u32][..], &[4, 5], &[0, 1, 2, 3]] {
            let mut row = Vec::new();
            for &slot in places {
                let index = tree.members.iter().position(|m| m.place == Some(slot));
                if let Some(i) = index {
                    assigned[i] = true;
                }
                row.push((index, Some(slot)));
            }
            rows.push(row);
        }
        let rest: Vec<_> = assigned
            .into_iter()
            .enumerate()
            .filter(|(_, placed)| !*placed)
            .map(|(i, _)| (Some(i), None))
            .collect();
        if !rest.is_empty() {
            rows.push(rest);
        }
    } else {
        let mut ranks = std::collections::BTreeMap::new();
        for (i, m) in tree.members.iter().enumerate() {
            ranks
                .entry(m.rank)
                .or_insert_with(Vec::new)
                .push((Some(i), None));
        }
        rows.extend(ranks.into_values().rev());
    }
    if rows.is_empty() {
        ui.label(tr("family.empty"));
        return;
    }
    let card = vec2(143., 65.);
    let step = card + vec2(11., 18.);
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1);
    let extent = vec2(step.x * columns as f32, step.y * rows.len() as f32);
    let (area, _) = ui.allocate_exact_size(extent, Sense::hover());
    let mut centers = std::collections::HashMap::new();
    let mut cards = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        for (c, &(index, slot)) in row.iter().enumerate() {
            let mid = area.min
                + vec2(
                    area.width() / 2. + (c as f32 + 0.5 - row.len() as f32 / 2.) * step.x,
                    r as f32 * step.y + card.y / 2. + 2.,
                );
            let rect = Rect::from_center_size(mid, card);
            if let Some(i) = index {
                centers.insert(tree.members[i].sim, rect);
            }
            cards.push((rect, index, slot));
        }
    }
    let stroke = Stroke::new(1.6, ui.visuals().selection.stroke.color);
    for m in &tree.members {
        if let Some(from) = m.superior.and_then(|id| centers.get(&id))
            && let Some(to) = centers.get(&m.sim)
        {
            let start = from.center_bottom();
            let end = to.center_top();
            let elbow = start.y + 10.;
            ui.painter().line(
                vec![
                    start,
                    egui::pos2(start.x, elbow),
                    egui::pos2(end.x, elbow),
                    end,
                ],
                stroke,
            );
        }
    }
    let mut movement = None;
    for (id, (rect, index, slot)) in cards.into_iter().enumerate() {
        let locked = slot.is_some_and(|s| story.is_some_and(|l| l < PLACES[s as usize].1));
        let (rank, label) = if let Some(i) = index {
            let m = &tree.members[i];
            (
                m.rank,
                format!("{}{}", if m.active { "● " } else { "" }, m.label),
            )
        } else if let Some(s) = slot {
            let state = if locked {
                "family.locked"
            } else {
                "family.empty"
            };
            (
                PLACES[s as usize].0,
                format!("{}{}", if editable { "+ " } else { "" }, tr(state)),
            )
        } else {
            continue;
        };
        let chosen = index.is_some() && *selected == index
            || index.is_none() && slot.is_some() && *target == slot && editable;
        let response = ui
            .interact(
                rect,
                ui.scope_id().with(("family-card", id)),
                Sense::click_and_drag(),
            )
            .on_hover_text(format!("{} · {label}", rank_label(rank)));
        let v = ui.visuals();
        let stroke = if chosen || response.hovered() {
            Stroke::new(1.7, v.selection.stroke.color)
        } else if locked {
            Stroke::new(1., v.warn_fg_color)
        } else {
            Stroke::new(1., v.weak_text_color().gamma_multiply(0.7))
        };
        let fill = if chosen {
            v.selection.bg_fill
        } else if response.hovered() {
            v.widgets.hovered.bg_fill
        } else if index.is_some() {
            v.widgets.inactive.bg_fill
        } else {
            v.extreme_bg_color
        };
        let paint = ui.painter().with_clip_rect(rect);
        paint.rect(rect, 6., fill, stroke, StrokeKind::Inside);
        let center = rect.center();
        paint.text(
            center - vec2(0., 18.),
            Align2::CENTER_CENTER,
            rank_label(rank),
            FontId::proportional(14.),
            v.strong_text_color(),
        );
        let color = if locked {
            v.warn_fg_color
        } else if index.is_none() && !chosen {
            v.hyperlink_color
        } else {
            v.text_color()
        };
        paint.text(
            center,
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.),
            color,
        );
        if let Some(s) = slot {
            let meta = doctor_toolkit_mods::i18n::trf(
                "family.slot_hint",
                &[("n", &(s + 1)), ("level", &PLACES[s as usize].1)],
            );
            paint.text(
                center + vec2(0., 17.),
                Align2::CENTER_CENTER,
                meta,
                FontId::proportional(11.),
                v.weak_text_color(),
            );
        }
        if response.clicked() {
            *selected = index;
            *target = if editable && index.is_none() {
                slot
            } else {
                None
            };
        }
        if player && editable {
            if let Some(i) = index {
                response.dnd_set_drag_payload(Drag(i));
            }
            if let Some(slot) = slot
                && let Some(source) = response.dnd_release_payload::<Drag>()
            {
                movement = Some((source.0, slot));
            }
        }
    }
    if let Some((i, p)) = movement
        && tree.move_to(i, p)
    {
        *target = None;
        *selected = Some(i);
    }
}
