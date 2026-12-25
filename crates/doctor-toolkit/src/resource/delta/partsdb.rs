//! Deltas of parts databases: parts, variants, looks (items of presets) and
//! sets added, and variants and looks allowed in sets, everything addressed by
//! name.
//!
//! ```json
//! {"format":1,"kind":"partsdb","ops":[
//!   {"op":"add_part","name":"doctor_hat","slot":"a_hat","models":["11111111","22222222","00000000","00000000","00000000"]},
//!   {"op":"add_variant","name":"doctor_hat","parts":["doctor_hat"]},
//!   {"op":"allow","set":"fam_granados","slot":"a_hat","variant":"doctor_hat"}
//! ]}
//! {"format":2,"kind":"partsdb","ops":[
//!   {"op":"add_item","preset":"crew","name":"sal","swaps":[{"from":"0266681f","to":"5d0c7e11","damaged":"00000000"}]},
//!   {"op":"allow_item","set":"mobface","preset":"crew","item":"sal"},
//!   {"op":"add_set","name":"guy_sal","choices":[{"slot":"a_hat","variants":["doctor_hat"]}],"groups":["crew"]}
//! ]}
//! ```
//!
//! The second document is of version 2: a new crew member with a look of his
//! own adds an item to a preset and allows it in every set that uses the
//! preset, any other new character with clothes of his own adds a set.
//!
//! Indices are not stable between versions of a database (a mod below may
//! add its own parts), names are. Any other change — a slot, a blender or a
//! group added, a part, an item or a set edited — keeps the database whole.

use serde::{Deserialize, Serialize};

use super::{Applied, Delta, FORMAT, FORMAT_1, Kind, Report, check_head, checked};
use crate::resource::partsdb::{
    MODEL_SLOTS, MaterialChoice, MaterialSwap, Part, PartMaterials, PartsDb, Preset, PresetChoice,
    PresetItem, Set, SlotChoice,
};
use crate::resource::simgroup::Hash32;
use crate::{Error, Result};

/// A delta of a parts database.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartsDelta {
    pub format: u32,
    pub kind: Kind,
    pub ops: Vec<Op>,
}

impl PartsDelta {
    /// Refuses operations of a later version than the document says.
    pub(super) fn validate(&self) -> Result<()> {
        match self.ops.iter().position(Op::is_of_format_2) {
            Some(i) if self.format < 2 => Err(Error::InvalidArgument(format!(
                "operation {} is of version 2 of the document, which says {}",
                i + 1,
                self.format
            ))),
            _ => Ok(()),
        }
    }
}

/// The variants a new set picks from in a slot, by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedChoice {
    pub slot: String,
    pub variants: Vec<String>,
}

/// The materials a new set picks from for a part, the part by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedMaterials {
    pub part: String,
    pub materials: Vec<MaterialChoice>,
}

/// The items of a preset a new set may use, by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedItems {
    pub preset: String,
    pub items: Vec<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One operation on a parts database.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Adds a part (one model in every level of detail).
    AddPart {
        name: String,
        /// Name of the slot the part occupies.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slot: Option<String>,
        models: [Hash32; MODEL_SLOTS],
        #[serde(default, skip_serializing_if = "String::is_empty")]
        label: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
    },
    /// Adds a variant: a named combination of parts, the parts by name.
    AddVariant { name: String, parts: Vec<String> },
    /// Lets a set pick a variant in a slot; with `only` the variant becomes
    /// the only choice of the slot.
    Allow {
        set: String,
        slot: String,
        variant: String,
        #[serde(default, skip_serializing_if = "is_false")]
        only: bool,
    },
    /// Adds a preset without items (version 2).
    AddPreset { name: String },
    /// Adds an item to a preset: a look, the materials drawn instead of
    /// others (version 2).
    AddItem {
        preset: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blender: Option<String>,
        swaps: Vec<MaterialSwap>,
    },
    /// Lets a set use an item of a preset (version 2).
    AllowItem {
        set: String,
        preset: String,
        item: String,
    },
    /// Adds a set, everything in it by name (version 2).
    AddSet {
        name: String,
        choices: Vec<NamedChoice>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        materials: Vec<NamedMaterials>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        presets: Vec<NamedItems>,
        /// Groups the set is in.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        groups: Vec<String>,
    },
}

impl Op {
    /// What the operation addresses, as the notes of [`apply`] name it.
    pub fn target(&self) -> String {
        match self {
            Self::AddPart { name, .. } => format!("part `{name}`"),
            Self::AddVariant { name, .. } => format!("variant `{name}`"),
            Self::Allow {
                set, slot, variant, ..
            } => format!("variant `{variant}` in slot `{slot}` of set `{set}`"),
            Self::AddPreset { name } => format!("preset `{name}`"),
            Self::AddItem { preset, name, .. } => format!("item `{name}` of preset `{preset}`"),
            Self::AllowItem { set, preset, item } => {
                format!("item `{item}` of preset `{preset}` in set `{set}`")
            }
            Self::AddSet { name, .. } => format!("set `{name}`"),
        }
    }

    /// Whether the operation came with version 2 of the document.
    pub fn is_of_format_2(&self) -> bool {
        matches!(
            self,
            Self::AddPreset { .. }
                | Self::AddItem { .. }
                | Self::AllowItem { .. }
                | Self::AddSet { .. }
        )
    }
}

/// The delta that turns `base` into `mine`, or `None` when the change is
/// more than parts, variants, items and sets added at the end and variants
/// and items allowed, or the delta does not give `mine` back byte for byte.
pub fn diff(base: &[u8], mine: &[u8]) -> Result<Option<PartsDelta>> {
    let old = PartsDb::parse(base)?;
    let new = PartsDb::parse(mine)?;
    let Some(ops) = ops_between(&old, &new) else {
        return Ok(None);
    };
    let delta = PartsDelta {
        format: match ops.iter().any(Op::is_of_format_2) {
            true => FORMAT,
            false => FORMAT_1,
        },
        kind: Kind::PartsDb,
        ops,
    };
    Ok(match checked(Delta::PartsDb(delta), base, mine) {
        Some(Delta::PartsDb(delta)) => Some(delta),
        _ => None,
    })
}

fn ops_between(old: &PartsDb, new: &PartsDb) -> Option<Vec<Op>> {
    let same_rest = |a: &Set, b: &Set| (&a.name, &a.materials) == (&b.name, &b.materials);
    let grown = |a: &Preset, b: &Preset| a.name == b.name && b.items.starts_with(&a.items);
    if (&old.name, old.kind, &old.slots, &old.blenders)
        != (&new.name, new.kind, &new.slots, &new.blenders)
        || !new.parts.starts_with(&old.parts)
        || !new.variants.starts_with(&old.variants)
        || old.presets.len() > new.presets.len()
        || !(old.presets.iter().zip(&new.presets)).all(|(a, b)| grown(a, b))
        || old.sets.len() > new.sets.len()
        || !old.sets.iter().zip(&new.sets).all(|(a, b)| same_rest(a, b))
        || old.groups.len() != new.groups.len()
        || !(old.groups.iter().zip(&new.groups))
            .all(|(a, b)| a.name == b.name && b.sets.starts_with(&a.sets))
    {
        return None;
    }
    let mut ops = Vec::new();
    for part in &new.parts[old.parts.len()..] {
        ops.push(Op::AddPart {
            name: part.name.clone(),
            slot: match part.slot {
                Some(slot) => Some(new.slots.get(slot)?.clone()),
                None => None,
            },
            models: part.models,
            label: part.label.clone(),
            tags: part.tags.clone(),
        });
    }
    for variant in &new.variants[old.variants.len()..] {
        ops.push(Op::AddVariant {
            name: variant.name.clone(),
            parts: variant
                .parts
                .iter()
                .map(|&p| new.parts.get(p as usize).map(|part| part.name.clone()))
                .collect::<Option<_>>()?,
        });
    }
    for (k, preset) in new.presets.iter().enumerate() {
        let before = match old.presets.get(k) {
            Some(was) => was.items.len(),
            None => {
                ops.push(Op::AddPreset {
                    name: preset.name.clone(),
                });
                0
            }
        };
        for item in &preset.items[before..] {
            ops.push(Op::AddItem {
                preset: preset.name.clone(),
                name: item.name.clone(),
                blender: match item.blender {
                    Some(b) => Some(new.blenders.get(b)?.name.clone()),
                    None => None,
                },
                swaps: item.swaps.clone(),
            });
        }
    }
    let item_name = |preset: usize, item: usize| {
        let preset = new.presets.get(preset)?;
        Some((preset.name.clone(), preset.items.get(item)?.name.clone()))
    };
    for (a, b) in old.sets.iter().zip(&new.sets) {
        for (k, choice) in b.presets.iter().enumerate() {
            let before: &[usize] = match a.presets.get(k) {
                Some(was) if was.preset != choice.preset => return None,
                Some(was) => &was.items,
                None if choice.items.is_empty() => return None,
                None => &[],
            };
            if !choice.items.starts_with(before) {
                return None;
            }
            for &item in &choice.items[before.len()..] {
                let (preset, item) = item_name(choice.preset, item)?;
                ops.push(Op::AllowItem {
                    set: b.name.clone(),
                    preset,
                    item,
                });
            }
        }
        if b.presets.len() < a.presets.len() || b.choices.len() < a.choices.len() {
            return None;
        }
        for (k, choice) in b.choices.iter().enumerate() {
            let before: &[usize] = match a.choices.get(k) {
                Some(was) if was.slot != choice.slot => return None,
                Some(was) => &was.variants,
                None => &[],
            };
            let allow = |variant: usize, only: bool| {
                Some(Op::Allow {
                    set: b.name.clone(),
                    slot: new.slots.get(choice.slot)?.clone(),
                    variant: new.variants.get(variant)?.name.clone(),
                    only,
                })
            };
            if choice.variants.starts_with(before) {
                // A new choice with no variants cannot be made by allowing one.
                if choice.variants.is_empty() && a.choices.get(k).is_none() {
                    return None;
                }
                for &variant in &choice.variants[before.len()..] {
                    ops.push(allow(variant, false)?);
                }
            } else if let [variant] = choice.variants[..] {
                ops.push(allow(variant, true)?);
            } else {
                return None;
            }
        }
    }
    for (k, set) in new.sets.iter().enumerate().skip(old.sets.len()) {
        ops.push(added_set(new, k, set)?);
    }
    Some(ops)
}

/// The set `set`, number `k` of `db`, as an operation.
fn added_set(db: &PartsDb, k: usize, set: &Set) -> Option<Op> {
    let mut choices = Vec::new();
    for choice in &set.choices {
        let variants = choice.variants.iter();
        choices.push(NamedChoice {
            slot: db.slots.get(choice.slot)?.clone(),
            variants: variants
                .map(|&v| db.variants.get(v).map(|v| v.name.clone()))
                .collect::<Option<_>>()?,
        });
    }
    let mut materials = Vec::new();
    for m in &set.materials {
        materials.push(NamedMaterials {
            part: db.parts.get(m.part)?.name.clone(),
            materials: m.materials.clone(),
        });
    }
    let mut presets = Vec::new();
    for choice in &set.presets {
        let preset = db.presets.get(choice.preset)?;
        let items = choice.items.iter();
        presets.push(NamedItems {
            preset: preset.name.clone(),
            items: items
                .map(|&i| preset.items.get(i).map(|i| i.name.clone()))
                .collect::<Option<_>>()?,
        });
    }
    Some(Op::AddSet {
        name: set.name.clone(),
        choices,
        materials,
        presets,
        groups: (db.groups.iter())
            .filter(|g| g.sets.contains(&k))
            .map(|g| g.name.clone())
            .collect(),
    })
}

/// The set an [`Op::AddSet`] makes in `db`, or what the database does not
/// have for it.
fn set_of(
    db: &PartsDb,
    name: &str,
    choices: &[NamedChoice],
    materials: &[NamedMaterials],
    presets: &[NamedItems],
) -> std::result::Result<Set, String> {
    let mut set = Set {
        name: name.to_owned(),
        choices: Vec::new(),
        materials: Vec::new(),
        presets: Vec::new(),
    };
    for choice in choices {
        let slot = (db.slot_index(&choice.slot)).ok_or(format!("slot `{}`", choice.slot))?;
        let mut variants = Vec::new();
        for v in &choice.variants {
            variants.push(db.variant_index(v).ok_or(format!("variant `{v}`"))?);
        }
        set.choices.push(SlotChoice { slot, variants });
    }
    for m in materials {
        set.materials.push(PartMaterials {
            part: db.part_index(&m.part).ok_or(format!("part `{}`", m.part))?,
            materials: m.materials.clone(),
        });
    }
    for choice in presets {
        let preset =
            preset_index(db, &choice.preset).ok_or(format!("preset `{}`", choice.preset))?;
        let mut items = Vec::new();
        for i in &choice.items {
            let item = item_index(&db.presets[preset], i);
            items.push(item.ok_or(format!("item `{i}` of preset `{}`", choice.preset))?);
        }
        set.presets.push(PresetChoice { preset, items });
    }
    Ok(set)
}

fn preset_index(db: &PartsDb, name: &str) -> Option<usize> {
    let same = |p: &Preset| p.name.eq_ignore_ascii_case(name);
    db.presets.iter().position(same)
}

fn item_index(preset: &Preset, name: &str) -> Option<usize> {
    let same = |i: &PresetItem| i.name.eq_ignore_ascii_case(name);
    preset.items.iter().position(same)
}

/// Applies `delta` to the database `base`. An operation that names a slot,
/// a part, a variant or a set the database does not have is skipped and
/// listed; a new part or variant whose name is taken is an error.
pub fn apply(delta: &PartsDelta, base: &[u8]) -> Result<Applied> {
    check_head(delta.format, delta.kind, Kind::PartsDb)?;
    for (i, op) in delta.ops.iter().enumerate() {
        // The database keeps its strings NUL-terminated.
        let names: Vec<&String> = match op {
            Op::AddPart {
                name, label, tags, ..
            } => [name, label].into_iter().chain(tags).collect(),
            Op::AddVariant { name, .. }
            | Op::AddPreset { name }
            | Op::AddItem { name, .. }
            | Op::AddSet { name, .. } => vec![name],
            Op::Allow { .. } | Op::AllowItem { .. } => Vec::new(),
        };
        if names.iter().any(|name| name.contains('\0')) {
            return Err(Error::InvalidArgument(format!(
                "operation {}: a name contains a NUL byte",
                i + 1
            )));
        }
    }
    let mut db = PartsDb::parse(base)?;
    let mut report = Report::default();
    for (i, op) in delta.ops.iter().enumerate() {
        let taken = |what: &str, name: &str| {
            Error::InvalidArgument(format!(
                "operation {}: the database already has a {what} named `{name}`",
                i + 1
            ))
        };
        match op {
            Op::AddPart {
                name,
                slot,
                models,
                label,
                tags,
            } => {
                let target = op.target();
                if db.part_index(name).is_some() {
                    return Err(taken("part", name));
                }
                let slot = match slot {
                    None => None,
                    Some(slot) => match db.slot_index(slot) {
                        Some(index) => Some(index),
                        None => {
                            report.skip(i, target, format!("the database has no slot `{slot}`"));
                            continue;
                        }
                    },
                };
                db.add_part(Part {
                    name: name.clone(),
                    slot,
                    models: *models,
                    label: label.clone(),
                    tags: tags.clone(),
                })?;
                report.applied();
            }
            Op::AddVariant { name, parts } => {
                let target = op.target();
                if db.variant_index(name).is_some() {
                    return Err(taken("variant", name));
                }
                let found: std::result::Result<Vec<u16>, &String> = parts
                    .iter()
                    .map(|part| db.part_index(part).map(|p| p as u16).ok_or(part))
                    .collect();
                match found {
                    Ok(parts) => {
                        db.add_variant(name, parts)?;
                        report.applied();
                    }
                    Err(part) => {
                        report.skip(i, target, format!("the database has no part `{part}`"));
                    }
                }
            }
            Op::Allow {
                set,
                slot,
                variant,
                only,
            } => {
                let target = op.target();
                let missing = match (
                    db.set_index(set),
                    db.slot_index(slot),
                    db.variant_index(variant),
                ) {
                    (Some(set), Some(slot), Some(variant)) => {
                        db.allow_variant(set, slot, variant, *only)?;
                        report.applied();
                        continue;
                    }
                    (None, _, _) => format!("set `{set}`"),
                    (_, None, _) => format!("slot `{slot}`"),
                    (_, _, None) => format!("variant `{variant}`"),
                };
                report.skip(i, target, format!("the database has no {missing}"));
            }
            // A preset of the same name serves both.
            Op::AddPreset { name } => {
                if preset_index(&db, name).is_none() {
                    db.presets.push(Preset {
                        name: name.clone(),
                        items: Vec::new(),
                    });
                }
                report.applied();
            }
            Op::AddItem {
                preset,
                name,
                blender,
                swaps,
            } => {
                let Some(p) = preset_index(&db, preset) else {
                    let why = format!("the database has no preset `{preset}`");
                    report.skip(i, op.target(), why);
                    continue;
                };
                let blender = match blender {
                    None => None,
                    Some(b) => match db.blenders.iter().position(|x| x.name == *b) {
                        Some(b) => Some(b),
                        None => {
                            let why = format!("the database has no blender `{b}`");
                            report.skip(i, op.target(), why);
                            continue;
                        }
                    },
                };
                let item = PresetItem {
                    name: name.clone(),
                    blender,
                    swaps: swaps.clone(),
                };
                match item_index(&db.presets[p], name) {
                    Some(there) if db.presets[p].items[there] == item => {}
                    Some(_) => return Err(taken("look", name)),
                    None => db.presets[p].items.push(item),
                }
                report.applied();
            }
            Op::AllowItem { set, preset, item } => {
                let missing = match (db.set_index(set), preset_index(&db, preset)) {
                    (None, _) => format!("set `{set}`"),
                    (_, None) => format!("preset `{preset}`"),
                    (Some(s), Some(p)) => match item_index(&db.presets[p], item) {
                        None => format!("item `{item}` of preset `{preset}`"),
                        Some(item) => {
                            let choices = &mut db.sets[s].presets;
                            match choices.iter_mut().find(|c| c.preset == p) {
                                Some(c) if c.items.contains(&item) => {}
                                Some(c) => c.items.push(item),
                                None => choices.push(PresetChoice {
                                    preset: p,
                                    items: vec![item],
                                }),
                            }
                            report.applied();
                            continue;
                        }
                    },
                };
                report.skip(i, op.target(), format!("the database has no {missing}"));
            }
            Op::AddSet {
                name,
                choices,
                materials,
                presets,
                groups,
            } => {
                if db.set_index(name).is_some() {
                    return Err(taken("set", name));
                }
                match set_of(&db, name, choices, materials, presets) {
                    Ok(set) => {
                        db.sets.push(set);
                        let new = db.sets.len() - 1;
                        for group in &mut db.groups {
                            if groups.contains(&group.name) {
                                group.sets.push(new);
                            }
                        }
                        report.applied();
                    }
                    Err(missing) => {
                        let why = format!("the database has no {missing}");
                        report.skip(i, op.target(), why);
                    }
                }
            }
        }
    }
    let data = if report.any_applied() {
        db.encode()?
    } else {
        base.to_vec()
    };
    Ok(report.finish(data))
}
