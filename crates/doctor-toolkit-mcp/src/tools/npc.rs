//! New characters (`doctor_toolkit::npc`): whom one can be made after and
//! what he can wear, making one, checking one.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::npc::{self, BaseKind, CharacterSpec, POSES, SPECIALTIES};
use doctor_toolkit::workspace::Workspace;

use super::edit::finish;
use super::{Output, clamp};
use crate::state::{ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CharacterBasesParams {
    /// Only those whose designer name or name on screen has this text.
    #[serde(default)]
    pub filter: Option<String>,
    /// Only one kind: citizen, worker, merchant, soldier, made_man, recruit,
    /// police, other.
    #[serde(default)]
    pub kind: Option<String>,
    /// Language of the names on screen (default `en`).
    #[serde(default)]
    pub language: Option<String>,
    /// One character (designer name or GUID): what he wears and the items of
    /// his preset.
    #[serde(default)]
    pub character: Option<String>,
    /// With `character`: the variants (clothes, heads) he can wear in this
    /// slot.
    #[serde(default)]
    pub slot: Option<String>,
    /// Skip this many (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many (default 60, at most 300).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CheckCharacterParams {
    /// Designer name (`NPC_CRW_SAL`) or GUID of the template.
    pub character: String,
    /// Look for his place in these streams too; the SimGroups the workspace
    /// changes are always looked at.
    #[serde(default)]
    pub streams: Vec<String>,
}

/// The workspace, or an empty one that is never written.
fn read_workspace(kit: &Toolkit) -> ToolResult<Workspace> {
    Ok(match kit.workspace()? {
        Some(ws) => ws,
        None => Workspace::for_game(&kit.game, Some(&kit.workspace_dir))?,
    })
}

pub fn character_bases(kit: &Toolkit, p: CharacterBasesParams) -> ToolResult<Output> {
    let ws = read_workspace(kit)?;
    let index = kit.resources();
    if let Some(name) = &p.character {
        let a = npc::appearance_of(&kit.game, index, &ws, name)?;
        if let Some(name) = &p.slot {
            let Some(slot) = a.db.slot_index(name) else {
                return fail(format!(
                    "no slot `{name}`: one of {}",
                    a.db.slots.join(", ")
                ));
            };
            return Ok(Output::Json(json!({
                "slot": name,
                "variants": a.variants(slot),
            })));
        }
        let slots: serde_json::Map<String, Value> = a
            .worn()
            .into_iter()
            .map(|(slot, worn)| {
                let of = a.variants(slot).len();
                (
                    a.db.slots[slot].clone(),
                    json!({ "wears": worn, "variants": of }),
                )
            })
            .collect();
        return Ok(Output::Json(json!({
            "database": a.db.name,
            "set": a.db.sets[a.set].name,
            "preset": a.preset.map(|p| &a.db.presets[p].name),
            "item": a.item,
            "items": a.items(),
            "slots": slots,
            "next": "`slot` lists the variants he can wear there",
        })));
    }
    let kind = match &p.kind {
        None => None,
        Some(k) => match BaseKind::ALL.into_iter().find(|b| b.slug() == k) {
            Some(kind) => Some(kind),
            None => {
                let all = BaseKind::ALL.map(BaseKind::slug).join(", ");
                return fail(format!("unknown kind `{k}`: one of {all}"));
            }
        },
    };
    let filter = p.filter.unwrap_or_default().to_lowercase();
    let has = |text: &str| text.to_lowercase().contains(&filter);
    let mut bases = npc::bases(&kit.game, index, &ws, p.language.as_deref().unwrap_or("en"))?;
    bases.retain(|b| {
        kind.is_none_or(|k| b.kind == k)
            && (has(&b.designer_name) || b.name.as_deref().is_some_and(has))
    });
    let offset = p.offset.unwrap_or(0);
    let limit = clamp(p.limit, 60, 300);
    let page: Vec<_> = bases.iter().skip(offset).take(limit).collect();
    Ok(Output::Json(json!({
        "total": bases.len(),
        "offset": offset,
        "characters": page,
        "poses": POSES,
        "specialties": SPECIALTIES.map(|(name, ..)| name),
        "next": "`character` shows what one can wear; create_character makes a new one after him (--allow-edits)",
    })))
}

pub fn create_character(kit: &Toolkit, p: CharacterSpec) -> ToolResult<Output> {
    p.validate()?;
    let mut access = kit.write_workspace(&format!("create_character: {}", p.id))?;
    let ws = &mut access.ws;
    let since = ws.head();
    let taken = kit.object_guids();
    let made = npc::create(&kit.game, kit.resources(), ws, &p, &|g| taken.contains(g))?;
    let label = ws.undo_label().unwrap_or_default().to_owned();
    finish(ws, since, &label, serde_json::to_value(&made)?)
}

pub fn check_character(kit: &Toolkit, p: CheckCharacterParams) -> ToolResult<Output> {
    let ws = read_workspace(kit)?;
    let checked = npc::check(&kit.game, kit.resources(), &ws, &p.character, &p.streams)?;
    Ok(Output::Json(serde_json::to_value(&checked)?))
}
