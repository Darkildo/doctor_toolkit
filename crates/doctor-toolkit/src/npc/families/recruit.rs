//! Stage starting properties of one Corleone recruit. A tree is untrusted:
//! resolve both GUIDs and the family in the current globals before each
//! operation. No save record, promotion, requester or mission is written.
use super::{Tree, class, global_groups, guid, string, word};
use crate::{
    Result,
    game::GameInstance,
    level::{Location, edit},
    npc::{bad, crew_values, find_character, find_item},
    resource::{
        simgroup::{Guid, SimGroup, Value},
        simgroup_edit::compare,
    },
    save::CORLEONE,
    workspace::Workspace,
};

pub(super) fn licence(flags: u32) -> Option<u8> {
    match flags & 0x18 {
        0 => Some(1),
        8 => Some(2),
        16 => Some(3),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Properties {
    pub specialties: u32,
    pub licence: u8,
    pub weapon: Option<Guid>,
    pub hired_message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub designer: String,
    pub sim: Guid,
    pub template: Guid,
    pub before: Properties,
    pub after: Properties,
}

pub fn preview(game: &GameInstance, ws: &Workspace, tree: &Tree, index: usize) -> Result<Preview> {
    Ok(prepare(game, ws, tree, index)?.0)
}

/// Confirm exactly the changes previewed. Unrelated workspace edits are
/// preserved. Changed targets or equipment require a fresh preview.
pub fn apply(
    game: &GameInstance,
    ws: &mut Workspace,
    tree: &Tree,
    index: usize,
    confirmed: &Preview,
) -> Result<()> {
    let (fresh, at, group) = prepare(game, ws, tree, index)?;
    if fresh != *confirmed || fresh.before == fresh.after {
        return Err(bad("recruit preview is stale or empty"));
    }
    let label = format!("Starting properties of {}", fresh.designer);
    edit::set_group(game, ws, &at.into(), &group, &label)?;
    Ok(())
}

fn prepare(
    game: &GameInstance,
    ws: &Workspace,
    tree: &Tree,
    index: usize,
) -> Result<(Preview, Location, SimGroup)> {
    tree.validate_format()?;
    let member = tree
        .members
        .get(index)
        .ok_or_else(|| bad("select a recruit"))?;
    if tree.family.0 != CORLEONE || tree.members.iter().filter(|m| m.sim == member.sim).count() != 1
    {
        return Err(bad("choose a unique recruit of the player's family"));
    }

    let mut groups = global_groups(game, ws)?;
    let objects = || {
        groups
            .iter()
            .flat_map(|(_, g)| g.objects.iter().map(move |o| (g, o)))
    };
    let unique = |id| objects().filter(|(_, o)| o.guid == id).count() == 1;
    let (g, s) = objects()
        .find(|(_, o)| o.guid == member.sim && o.class == class::SIM_NPC)
        .ok_or_else(|| bad("missing SimNpc"))?;
    let template = guid(g, s, class::SIM_NPC, 1).ok_or_else(|| bad("missing template"))?;
    if !unique(member.sim)
        || !unique(template)
        || objects()
            .filter(|(g, o)| {
                o.class == class::SIM_NPC && guid(g, o, class::SIM_NPC, 1) == Some(template)
            })
            .count()
            != 1
    {
        return Err(bad("ambiguous SimNpc or shared character template"));
    }
    let (k, npc, sim) = find_character(&groups, &template.to_string())?;
    let g = &groups[k].1;
    let o = &g.objects[npc];
    let designer = string(g, o, class::NPC, 2).unwrap_or_default();
    if o.guid != template
        || g.objects[sim].guid != member.sim
        || !designer.starts_with("NPC_CRW_")
        || word(g, o, class::SENTIENT, 2) != Some(CORLEONE)
    {
        return Err(bad(
            "only NPC_CRW_ recruits belonging to Corleone can be changed",
        ));
    }
    let crew = word(g, o, class::CREW, 0).ok_or_else(|| bad("missing crew flags"))?;
    let flags = word(g, s, class::SIM_NPC, 0).ok_or_else(|| bad("missing SimNpc flags"))?;
    let before = Properties {
        specialties: crew & 0xFC,
        licence: licence(flags).ok_or_else(|| bad("unknown starting weapon licence"))?,
        weapon: guid(g, o, class::COMMON_NPC, 1),
        hired_message: string(g, o, class::NPC, 31).unwrap_or_default().into(),
    };
    let weapon = member.weapon.or(before.weapon);
    if let Some(id) = weapon
        && (!unique(id) || find_item(&groups, &id.to_string(), true)? != id)
    {
        return Err(bad("ambiguous or missing Gun reference"));
    }
    let licence = member.licence.unwrap_or(before.licence);
    let (new_crew, hired, new_flags) = crew_values(crew, flags, member.specialties, licence)?;
    let mut edits = Vec::new();
    let mut after = Properties {
        specialties: member.specialties,
        licence,
        weapon,
        hired_message: before.hired_message.clone(),
    };
    if new_crew != crew {
        if before.hired_message != crew_values(crew, flags, before.specialties, before.licence)?.1 {
            return Err(bad("cannot replace a custom recruitment message"));
        }
        edits.push((npc, class::CREW, 0, Some(Value::Int(new_crew as i32))));
        if before.hired_message != hired {
            after.hired_message = hired.into();
            edits.push((
                npc,
                class::NPC,
                31,
                (!hired.is_empty()).then(|| Value::String(hired.into())),
            ));
        }
    }
    if new_flags != flags {
        edits.push((sim, class::SIM_NPC, 0, Some(Value::Int(new_flags as i32))));
    }
    if let Some(id) = weapon
        && weapon != before.weapon
    {
        edits.push((npc, class::COMMON_NPC, 1, Some(Value::Guid(id))));
    }
    let preview = Preview {
        designer: designer.to_owned(),
        template,
        sim: member.sim,
        before,
        after,
    };
    let (at, group) = groups.swap_remove(k);
    if edits.is_empty() {
        return Ok((preview, at, group));
    }
    let mut next = group.clone();
    for (object, class, index, value) in &edits {
        next.set_class_attr(*object, *class, *index, value.clone())?;
    }
    let next = SimGroup::parse(&next.encode())?;
    let (changed, structural) = compare(&group, &next);
    if !structural.is_empty()
        || changed.len() != edits.len()
        || !edits.iter().all(|(o, c, i, v)| {
            changed
                .iter()
                .any(|a| (a.object, a.class, a.index, a.new.as_ref()) == (*o, *c, *i, v.as_ref()))
        })
    {
        return Err(bad(
            "unexpected change outside the selected recruit's properties",
        ));
    }
    Ok((preview, at, next))
}
