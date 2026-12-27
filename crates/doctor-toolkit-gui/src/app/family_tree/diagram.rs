//! Rows indicate rank only. Draw edges solely for explicit draft links.
use super::{PLACES, Tree, rank_label};
use doctor_toolkit::save::CORLEONE;
use doctor_toolkit_mods::i18n::tr;
use egui::{Button, Rect, Sense, Stroke, Ui, vec2};

struct Drag(usize);

pub(super) fn show(
    ui: &mut Ui,
    tree: &mut Tree,
    story: Option<u16>,
    selected: &mut Option<usize>,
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
    let card = vec2(134., 52.);
    let step = card + vec2(12., 28.);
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
    for (rect, index, slot) in cards {
        let label = if let Some(i) = index {
            let m = &tree.members[i];
            format!(
                "{}{}\n{}",
                if m.active { "● " } else { "" },
                rank_label(m.rank),
                m.label
            )
        } else if let Some(s) = slot {
            let (rank, level) = PLACES[s as usize];
            let state = if story.is_some_and(|l| l < level) {
                "family.locked"
            } else {
                "family.empty"
            };
            format!("{}\n{}", rank_label(rank), tr(state))
        } else {
            continue;
        };
        let button = Button::selectable(index.is_some() && *selected == index, &label)
            .truncate()
            .sense(Sense::click_and_drag());
        let response = ui.put(rect, button).on_hover_text(label);
        if response.clicked() {
            *selected = index;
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
        *selected = Some(i);
    }
}
