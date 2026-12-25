//! The look of a character: which parts database, set, preset and item his
//! template names, and the changes a new look needs there.

use super::{CharacterSpec, Look, class, guid, material_hash, string};
use crate::character::parse_selection;
use crate::cutscene::assembly_of;
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::sdbm;
use crate::level::TYPE_METAMODEL;
use crate::resource::metamodel::MetaModel;
use crate::resource::partsdb::{
    MaterialSwap, PartsDb, Preset, PresetChoice, PresetItem, Selection,
};
use crate::resource::simgroup::{Hash32, Object, SimGroup};
use crate::workspace::Workspace;
use crate::{Error, Result};

const TYPE_PARTSDB: u32 = sdbm(b"partsdb");

/// Where the look of a character is, and what of it he wears.
#[derive(Debug, Clone)]
pub struct Appearance {
    /// Stream and resource of the parts database.
    pub location: (usize, usize),
    pub db: PartsDb,
    /// Index of the set.
    pub set: usize,
    /// Index of the preset in the database, when the template names one.
    pub preset: Option<usize>,
    /// Name of the item he wears.
    pub item: Option<String>,
}

impl Appearance {
    /// The choice of the preset item the game makes for him.
    pub fn selection(&self) -> Selection {
        let (Some(preset), Some(item)) = (self.preset, &self.item) else {
            return Selection::default();
        };
        let choice = format!("{}={item}", self.db.presets[preset].name);
        parse_selection(&self.db, self.set, &[choice]).unwrap_or_default()
    }

    /// The items of the preset his set may use.
    pub fn items(&self) -> Vec<&str> {
        let Some(preset) = self.preset else {
            return Vec::new();
        };
        let items = &self.db.presets[preset].items;
        self.db.sets[self.set]
            .presets
            .iter()
            .filter(|c| c.preset == preset)
            .flat_map(|c| &c.items)
            .filter_map(|&i| items.get(i).map(|it| it.name.as_str()))
            .collect()
    }

    /// The variants of `slot` a character can be dressed in: those any set
    /// of the database wears there, by name.
    pub fn variants(&self, slot: usize) -> Vec<&str> {
        let mut out: Vec<usize> = self
            .db
            .sets
            .iter()
            .flat_map(|s| &s.choices)
            .filter(|c| c.slot == slot)
            .flat_map(|c| c.variants.iter().copied())
            .collect();
        out.sort_unstable();
        out.dedup();
        let mut out: Vec<&str> = out
            .into_iter()
            .map(|v| self.db.variants[v].name.as_str())
            .collect();
        out.sort_unstable();
        out
    }

    /// What his set wears: slots and the variants the game picks from.
    pub fn worn(&self) -> Vec<(usize, Vec<&str>)> {
        self.db.sets[self.set]
            .choices
            .iter()
            .map(|c| {
                let names = c.variants.iter();
                (
                    c.slot,
                    names.map(|&v| self.db.variants[v].name.as_str()).collect(),
                )
            })
            .collect()
    }

    /// The look of `spec` as [`super::create()`] would make it, without
    /// recording anything: what a preview draws.
    pub fn with(&self, spec: &CharacterSpec) -> Result<Self> {
        let mut out = self.clone();
        let made = change(&mut out, &spec.look, &spec.id, spec.crew().is_some())?;
        out.item = made.item;
        Ok(out)
    }
}

/// The look of template `o`: the database is the one the `metamodel` of the
/// template names (`PartedModelPart.Assembly`), else the first that has the
/// set.
pub fn appearance(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    g: &SimGroup,
    o: &Object,
) -> Result<Appearance> {
    let set_name = string(g, o, class::PARTED, 2)
        .ok_or_else(|| Error::InvalidArgument("the template names no set of parts".into()))?;
    let assembly = g
        .model(o)
        .and_then(|id| {
            index
                .entries
                .iter()
                .find(|e| e.header.type_id == TYPE_METAMODEL && e.header.ids[3] == id)
        })
        .and_then(|e| {
            let data = ws
                .current_data(game, e.stream as usize, e.resource as usize)
                .ok()?;
            assembly_of(&MetaModel::parse(&data).ok()?)
        });
    let mut found: Option<((usize, usize), PartsDb, usize)> = None;
    for e in &index.entries {
        if e.header.type_id != TYPE_PARTSDB {
            continue;
        }
        let at = (e.stream as usize, e.resource as usize);
        let db = PartsDb::parse(&ws.current_data(game, at.0, at.1)?)?;
        let Some(set) = db.set_index(set_name) else {
            continue;
        };
        let named = assembly
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case(&db.name));
        if named || found.is_none() {
            found = Some((at, db, set));
        }
        if named {
            break;
        }
    }
    let (location, db, set) = found.ok_or_else(|| {
        Error::InvalidArgument(format!("no parts database has the set `{set_name}`"))
    })?;
    let preset = string(g, o, class::PARTED, 0).and_then(|p| {
        db.presets
            .iter()
            .position(|q| q.name.eq_ignore_ascii_case(p))
    });
    Ok(Appearance {
        location,
        db,
        set,
        preset,
        item: string(g, o, class::PARTED, 1).map(str::to_owned),
    })
}

/// The look of character `name` (designer name or GUID of the template).
pub fn appearance_of(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    name: &str,
) -> Result<Appearance> {
    let groups = super::global_groups(game, ws)?;
    let (k, npc, _) = super::find_character(&groups, name)?;
    let g = &groups[k].1;
    appearance(game, index, ws, g, &g.objects[npc])
}

/// What [`change`] did: the attributes of the new template.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Made {
    /// Set of his own, when he got one.
    pub set: Option<String>,
    pub preset: Option<String>,
    pub item: Option<String>,
    /// Whether the parts database changed.
    pub changed: bool,
}

fn no_item(a: &Appearance, name: &str) -> Error {
    let items = a.items();
    Error::InvalidArgument(if items.is_empty() {
        format!("the base has no appearance preset, so no item `{name}`")
    } else {
        format!(
            "the base has no look `{name}`: his set has {}",
            items.join(", ")
        )
    })
}

/// The item `name` of the preset of `a` its set may use.
fn item_of(a: &Appearance, name: &str) -> Result<usize> {
    let preset = a.preset.ok_or_else(|| no_item(a, name))?;
    a.db.presets[preset]
        .items
        .iter()
        .position(|i| i.name.eq_ignore_ascii_case(name))
        .filter(|&i| {
            let allowed = |c: &PresetChoice| c.preset == preset && c.items.contains(&i);
            a.db.sets[a.set].presets.iter().any(allowed)
        })
        .ok_or_else(|| no_item(a, name))
}

/// Lets every set that uses `preset` use its item `item`.
///
/// A crew member needs more than his own set: the game's menus dress a
/// character of the set `mobface` in the same item of the same preset
/// (`0x009C15E0`).
fn allow_everywhere(db: &mut PartsDb, preset: usize, item: usize) {
    for choice in db.sets.iter_mut().flat_map(|s| &mut s.presets) {
        if choice.preset == preset && !choice.items.contains(&item) {
            choice.items.push(item);
        }
    }
}

/// Changes the database of `a` for `look` of character `id`. Clothes of his
/// own (`parts`) need a set of his own. A crew member (`crew`) with other
/// materials alone keeps the set of his base, and the item with them is
/// allowed in every set of the preset.
pub(super) fn change(a: &mut Appearance, look: &Look, id: &str, crew: bool) -> Result<Made> {
    let mut made = Made {
        set: None,
        preset: a.preset.map(|p| a.db.presets[p].name.clone()),
        item: a.item.clone(),
        changed: false,
    };
    if let Some(mix) = &look.mix {
        let preset = a.preset.ok_or_else(|| no_item(a, &mix.first))?;
        let first = item_of(a, &mix.first)?;
        let second = item_of(a, &mix.second)?;
        let items = &a.db.presets[preset].items;
        if items.iter().any(|i| i.name.eq_ignore_ascii_case(&mix.name)) {
            return Err(Error::InvalidArgument(format!(
                "the preset {} already has the item `{}`: name the new look otherwise",
                a.db.presets[preset].name, mix.name
            )));
        }
        let mut new = items[first].clone();
        new.name = mix.name.clone();
        for (n, swap) in new.swaps.iter_mut().enumerate() {
            if n % 2 == 1
                && let Some(s) = items[second].swaps.iter().rfind(|s| s.from == swap.from)
            {
                swap.to = s.to;
            }
        }
        a.db.presets[preset].items.push(new);
        let item = a.db.presets[preset].items.len() - 1;
        allow_everywhere(&mut a.db, preset, item);
        made.item = Some(mix.name.clone());
        made.changed = true;
        a.item = made.item.clone();
        return Ok(made);
    }
    if let Some(name) = &look.item {
        let item = item_of(a, name)?;
        let preset = a.preset.expect("item_of found it");
        made.item = Some(a.db.presets[preset].items[item].name.clone());
    }
    if look.parts.is_empty() && look.materials.is_empty() {
        a.item = made.item.clone();
        return Ok(made);
    }
    made.changed = true;
    if !crew || !look.parts.is_empty() {
        let name = format!("{}_{id}", a.db.sets[a.set].name);
        if a.db.set_index(&name).is_some() {
            return Err(Error::InvalidArgument(format!(
                "the parts database already has the set `{name}`"
            )));
        }
        a.set = a.db.clone_set(a.set, &name)?;
        made.set = Some(name);
    }
    for (slot, variant) in &look.parts {
        let s =
            a.db.slot_index(slot)
                .ok_or_else(|| Error::InvalidArgument(format!("no slot `{slot}`")))?;
        let v =
            a.db.variant_index(variant)
                .ok_or_else(|| Error::InvalidArgument(format!("no variant `{variant}`")))?;
        a.db.allow_variant(a.set, s, v, true)?;
    }
    if !look.materials.is_empty() {
        let mut new = match (a.preset, &made.item) {
            (Some(_), Some(name)) => {
                let item = item_of(a, name)?;
                a.db.presets[a.preset.expect("checked")].items[item].clone()
            }
            _ => PresetItem {
                name: String::new(),
                blender: None,
                swaps: Vec::new(),
            },
        };
        new.name = id.to_owned();
        for (from, to) in &look.materials {
            let (from, to) = (Hash32(material_hash(from)), Hash32(material_hash(to)));
            match new.swaps.iter_mut().find(|s| s.from == from) {
                Some(s) => s.to = to,
                None => new.swaps.push(MaterialSwap {
                    from,
                    to,
                    damaged: Hash32(0),
                }),
            }
        }
        let preset = match a.preset {
            Some(p) => {
                if a.db.presets[p]
                    .items
                    .iter()
                    .any(|i| i.name.eq_ignore_ascii_case(id))
                {
                    return Err(Error::InvalidArgument(format!(
                        "the preset {} already has the item `{id}`",
                        a.db.presets[p].name
                    )));
                }
                a.db.presets[p].items.push(new);
                p
            }
            None => {
                let name = a.db.sets[a.set].name.clone();
                a.db.presets.push(Preset {
                    name: name.clone(),
                    items: vec![new],
                });
                made.preset = Some(name);
                a.db.presets.len() - 1
            }
        };
        let item = a.db.presets[preset].items.len() - 1;
        if crew {
            allow_everywhere(&mut a.db, preset, item);
        } else {
            let set = &mut a.db.sets[a.set];
            set.presets.retain(|c| c.preset != preset);
            set.presets.push(PresetChoice {
                preset,
                items: vec![item],
            });
        }
        a.preset = Some(preset);
        made.item = Some(id.to_owned());
    }
    a.item = made.item.clone();
    Ok(made)
}

/// Materials `look` names that neither the game nor the workspace has.
pub(super) fn unknown_materials(index: &ResourceIndex, ws: &Workspace, look: &Look) -> Vec<String> {
    use crate::create::TYPE_MATERIAL;
    look.materials
        .values()
        .filter(|name| {
            let hash = material_hash(name);
            let in_game = index
                .entries
                .iter()
                .any(|e| e.header.type_id == TYPE_MATERIAL && e.header.ids[3] == hash);
            !in_game
                && !ws
                    .changes()
                    .any(|c| c.key.type_id == TYPE_MATERIAL && c.key.ids[3] == hash)
        })
        .cloned()
        .collect()
}

/// The rig, the animation graph and the like the `Animated` packet names.
pub(super) fn animation_resources(g: &SimGroup, o: &Object) -> Vec<(u16, u32)> {
    [2, 3]
        .into_iter()
        .filter_map(|i| {
            guid(g, o, class::ANIMATED, i)?
                .resource_id()
                .map(|id| (i, id))
        })
        .collect()
}
