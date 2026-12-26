//! What two mods do to one resource, compared field by field.
//!
//! [`ModManager::conflicts`] tells which mods meet in a resource;
//! [`ModManager::compare`] tells where. Each mod is taken alone, on what the
//! mods it depends on give the resource (else the game's own data), so the
//! answer does not depend on the load order:
//!
//! - resources of the kinds that have deltas are compared by their
//!   operations: an attribute of an object, a text in a language, a variable;
//! - other resources the toolkit reads into JSON by the values in it, named
//!   by their path;
//! - the rest by ranges of bytes, when neither mod changed the size.

use std::collections::BTreeMap;
use std::ops::Range;

use serde::Serialize;
use serde_json::Value;

use super::fold::{Originals, Step, Want};
use super::manager::{ModManager, Removals};
use super::{ModResource, list_some};
use crate::game::GameInstance;
use crate::resource::delta::elements::{Operation, shorten};
use crate::resource::delta::{self, Delta};
use crate::resource::logic;
use crate::workspace::ResourceKey;
use crate::{Error, Result};

/// How many fields a comparison lists at most.
pub const MAX_FIELDS: usize = 500;

/// Which of the two mods changes a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldState {
    /// Only the first mod.
    First,
    /// Only the second mod.
    Second,
    /// Both, to the same value.
    Same,
    /// Both, to different values: one of them is lost.
    Differ,
}

/// One field two mods are compared by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Field {
    /// `object <GUID>, Entity.CMD_SetModel`, `string <hash>, language en`,
    /// `states.3.name`, `bytes 0x10..0x14`.
    pub field: String,
    pub state: FieldState,
    /// The value before the mods, when it is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
    /// What each mod gives it; `None`: it leaves the field alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second: Option<String>,
}

/// How two mods were compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ComparedBy {
    /// By operations on addressed elements.
    Elements,
    /// By the values of the resource read into JSON.
    Values,
    /// By ranges of bytes; what they mean is not known.
    Bytes,
    /// As a whole: the sizes differ, a mod removes or adds the resource.
    Whole,
}

/// Two mods in one resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Comparison {
    #[serde(serialize_with = "as_text")]
    pub key: ResourceKey,
    /// The ids of the two mods, as they were asked for.
    pub first: String,
    pub second: String,
    pub by: ComparedBy,
    /// Those the mods differ in first; at most [`MAX_FIELDS`].
    pub fields: Vec<Field>,
    /// How many more there are.
    pub more: usize,
}

fn as_text<S: serde::Serializer>(key: &ResourceKey, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.collect_str(key)
}

impl Comparison {
    /// The number of listed fields of a state.
    pub fn count(&self, state: FieldState) -> usize {
        self.fields.iter().filter(|f| f.state == state).count()
    }

    /// Whether some field is given two values.
    pub fn differs(&self) -> bool {
        self.count(FieldState::Differ) > 0
    }
}

/// What a set of mods gives a resource.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Given {
    Data(Vec<u8>),
    Removed,
    /// Neither the game nor the mods have it.
    Nothing,
}

impl Given {
    pub fn data(&self) -> Option<&[u8]> {
        match self {
            Self::Data(data) => Some(data),
            _ => None,
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Data(data) => format!("the whole resource, {} bytes", data.len()),
            Self::Removed => "the resource is removed".to_owned(),
            Self::Nothing => "no such resource".to_owned(),
        }
    }
}

/// One mod in a resource, on what it was made on.
pub(super) struct Side {
    pub base: Given,
    pub given: Given,
}

impl Side {
    /// The operations of the mod, when its change is some.
    pub fn operations(&self, key: &ResourceKey) -> Result<Option<Vec<Operation>>> {
        let (Some(base), Some(mine)) = (self.base.data(), self.given.data()) else {
            return Ok(None);
        };
        // Data that does not read is compared as bytes.
        Ok(delta::operations(key.type_id, base, mine)
            .ok()
            .flatten()
            .as_ref()
            .map(Delta::take_apart))
    }
}

impl ModManager {
    /// What the mods `ids`, in this order, give the resource `key`. A delta
    /// that is refused is an error.
    pub(super) fn given(
        &self,
        originals: &mut Originals<'_>,
        key: &ResourceKey,
        ids: &[&str],
    ) -> Result<Given> {
        let mut chain: Vec<(usize, &ModResource)> = Vec::new();
        for id in ids {
            let index = self.position(id)?;
            let m = &self.mods()[index];
            let entries = m.manifest.resources.iter().filter(|r| r.key == *key);
            chain.extend(entries.map(|r| (index, r)));
        }
        let removals = Removals::of(&chain);
        if removals.by.is_some() {
            return Ok(Given::Removed);
        }
        let chain = removals.rest;
        let whole = chain.iter().rposition(|(_, r)| !r.is_delta());
        let start = match whole {
            Some(w) => {
                let (index, resource) = chain[w];
                let store = self.mods()[index].store();
                Some(store.get(&resource.payload)?)
            }
            None => originals.data(key)?,
        };
        if chain.len() == whole.map_or(0, |w| w + 1) {
            return Ok(start.map_or(Given::Nothing, Given::Data));
        }
        let fold = self.fold(originals, key, &chain, Want::Data)?;
        for (step, (index, _)) in fold.steps.iter().zip(&chain) {
            if let Step::Delta(outcome) = step
                && let Some(error) = &outcome.error
            {
                return Err(Error::mod_error(format!(
                    "{key}: the changes of mod `{}` cannot be merged with those of the mods \
                     below it: {error}. Only one of the mods can be used",
                    self.mods()[*index].id
                )));
            }
        }
        Ok(match (fold.folded, &fold.result) {
            (true, Some(result)) => Given::Data(self.folded_data(result)?),
            _ => start.map_or(Given::Nothing, Given::Data),
        })
    }

    /// The mods `id` depends on, in load order.
    pub(super) fn bases_of(&self, id: &str) -> Vec<&str> {
        let deps = self.dependencies(id);
        self.mods()
            .iter()
            .filter(|m| m.problem.is_none() && deps.contains(&m.id))
            .map(|m| m.id.as_str())
            .collect()
    }

    /// The mod `id` alone in the resource `key`.
    pub(super) fn side(
        &self,
        originals: &mut Originals<'_>,
        key: &ResourceKey,
        id: &str,
    ) -> Result<Side> {
        let mut ids = self.bases_of(id);
        let base = self.given(originals, key, &ids)?;
        ids.push(id);
        let given = self.given(originals, key, &ids)?;
        Ok(Side { base, given })
    }

    /// The resources both installed mods `first` and `second` change, add or
    /// remove, sorted.
    pub fn shared_keys(&self, first: &str, second: &str) -> Result<Vec<ResourceKey>> {
        let keys = |id: &str| -> Result<Vec<&ResourceKey>> {
            let m = &self.mods()[self.position(id)?];
            Ok(m.manifest.resources.iter().map(|r| &r.key).collect())
        };
        let theirs: std::collections::HashSet<&ResourceKey> = keys(second)?.into_iter().collect();
        let mut shared: Vec<ResourceKey> = keys(first)?
            .into_iter()
            .filter(|k| theirs.contains(k))
            .cloned()
            .collect();
        shared.sort();
        shared.dedup();
        Ok(shared)
    }

    /// Compares what the installed mods `first` and `second` do to the
    /// resource `key` (see the module). Both must have a part in it.
    pub fn compare(
        &self,
        game: &GameInstance,
        key: &ResourceKey,
        first: &str,
        second: &str,
    ) -> Result<Comparison> {
        if first == second {
            return Err(Error::mod_error("two different mods are compared"));
        }
        let shared = self.shared_keys(first, second)?;
        if !shared.contains(key) {
            let text: Vec<String> = shared.iter().map(ToString::to_string).collect();
            return Err(Error::mod_error(format!(
                "mods `{first}` and `{second}` do not both have {key}; {}",
                match text.is_empty() {
                    true => "they share no resource".to_owned(),
                    false => format!("they share {}", list_some(&text)),
                }
            )));
        }
        let mut originals = self.originals(game);
        let one = self.side(&mut originals, key, first)?;
        let two = self.side(&mut originals, key, second)?;
        let (by, mut fields) = compare_sides(key, &one, &two)?;
        fields.sort_by_key(|f| f.state != FieldState::Differ);
        let more = fields.len().saturating_sub(MAX_FIELDS);
        fields.truncate(MAX_FIELDS);
        Ok(Comparison {
            key: key.clone(),
            first: first.to_owned(),
            second: second.to_owned(),
            by,
            fields,
            more,
        })
    }
}

pub(super) fn compare_sides(
    key: &ResourceKey,
    one: &Side,
    two: &Side,
) -> Result<(ComparedBy, Vec<Field>)> {
    if let (Some(a), Some(b)) = (one.operations(key)?, two.operations(key)?) {
        return Ok((ComparedBy::Elements, operation_fields(&a, &b)));
    }
    if let (Some(base), Some(a), Some(b)) = (one.base.data(), one.given.data(), two.given.data()) {
        let json = |data: &[u8]| logic::to_json(key.type_id, data).and_then(Result::ok);
        if let (Some(base), Some(a), Some(b)) = (json(base), json(a), json(b)) {
            return Ok((ComparedBy::Values, value_fields(&base, &a, &b)));
        }
        if base.len() == a.len() && base.len() == b.len() {
            return Ok((ComparedBy::Bytes, byte_fields(base, a, b)));
        }
    }
    let field = Field {
        field: "the resource".to_owned(),
        state: match one.given == two.given {
            true => FieldState::Same,
            false => FieldState::Differ,
        },
        original: Some(one.base.describe()),
        first: Some(one.given.describe()),
        second: Some(two.given.describe()),
    };
    Ok((ComparedBy::Whole, vec![field]))
}

/// The elements two lists of operations give, in the order of the lists.
fn operation_fields(a: &[Operation], b: &[Operation]) -> Vec<Field> {
    let mut fields = Vec::new();
    for op in a {
        let met: Vec<&Operation> = b.iter().filter(|o| o.meets(op)).collect();
        let second = match met.as_slice() {
            [] => None,
            [other] if other.target == op.target => Some(other.value_text()),
            // One removes the object the other changes parts of.
            others => Some(match others[0].removes() {
                true => others[0].value_text(),
                false => format!("changed: {}", list_targets(others, &op.target)),
            }),
        };
        fields.push(Field {
            field: op.target.clone(),
            state: match met.as_slice() {
                [] => FieldState::First,
                [other] if other.same_result(op) => FieldState::Same,
                _ => FieldState::Differ,
            },
            original: op.old_text(),
            first: Some(op.value_text()),
            second,
        });
    }
    for op in b.iter().filter(|o| !a.iter().any(|x| x.meets(o))) {
        fields.push(Field {
            field: op.target.clone(),
            state: FieldState::Second,
            original: op.old_text(),
            first: None,
            second: Some(op.value_text()),
        });
    }
    fields
}

/// The parts of `whole` the operations address.
fn list_targets(ops: &[&Operation], whole: &str) -> String {
    let parts: Vec<String> = ops
        .iter()
        .map(|o| {
            let rest = o.target.strip_prefix(whole).unwrap_or(&o.target);
            format!("{} = {}", rest.trim_start_matches(", "), o.value_text())
        })
        .collect();
    shorten(parts.join("; "))
}

/// The values of a JSON document by path (`states.3.name`).
fn leaves(value: &Value, path: String, out: &mut BTreeMap<String, String>) {
    let below = |name: &str| match path.is_empty() {
        true => name.to_owned(),
        false => format!("{path}.{name}"),
    };
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (name, value) in fields {
                leaves(value, below(name), out);
            }
        }
        Value::Array(list) if !list.is_empty() => {
            for (i, value) in list.iter().enumerate() {
                leaves(value, below(&i.to_string()), out);
            }
        }
        value => {
            out.insert(path, value.to_string());
        }
    }
}

fn value_fields(base: &Value, a: &Value, b: &Value) -> Vec<Field> {
    let of = |value: &Value| {
        let mut out = BTreeMap::new();
        leaves(value, String::new(), &mut out);
        out
    };
    let (base, a, b) = (of(base), of(a), of(b));
    let mut paths: Vec<&String> = base.keys().chain(a.keys()).chain(b.keys()).collect();
    paths.sort();
    paths.dedup();
    // Cut for the report only, after they are compared.
    let shown = |value: Option<&String>| match value {
        Some(text) => shorten(text.clone()),
        None => "not there".to_owned(),
    };
    paths
        .into_iter()
        .filter_map(|path| {
            let (was, one, two) = (base.get(path), a.get(path), b.get(path));
            Some(Field {
                field: path.clone(),
                state: state_of(&was, &one, &two)?,
                original: Some(shown(was)),
                first: (one != was).then(|| shown(one)),
                second: (two != was).then(|| shown(two)),
            })
        })
        .collect()
}

/// The state of a value, by whether each mod left it as it `was`; `None`
/// when both did.
fn state_of<T: PartialEq + ?Sized>(was: &T, one: &T, two: &T) -> Option<FieldState> {
    match (one != was, two != was) {
        (false, false) => None,
        (true, false) => Some(FieldState::First),
        (false, true) => Some(FieldState::Second),
        (true, true) if one == two => Some(FieldState::Same),
        (true, true) => Some(FieldState::Differ),
    }
}

/// Ranges of bytes both or one of the mods changed; the three are of one
/// size. The bytes are taken by words of four, as most numbers of the game
/// are; words of one state that follow each other are one range.
fn byte_fields(base: &[u8], a: &[u8], b: &[u8]) -> Vec<Field> {
    let mut runs: Vec<(Range<usize>, FieldState)> = Vec::new();
    for start in (0..base.len()).step_by(4) {
        let range = start..base.len().min(start + 4);
        let word = |data: &[u8]| data[range.clone()].to_vec();
        let Some(state) = state_of(&word(base), &word(a), &word(b)) else {
            continue;
        };
        match runs.last_mut() {
            Some((last, was)) if last.end == range.start && *was == state => last.end = range.end,
            _ => runs.push((range, state)),
        }
    }
    let hex = |data: &[u8]| {
        const SHOWN: usize = 16;
        let mut text: String = data
            .iter()
            .take(SHOWN)
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        if data.len() > SHOWN {
            text.push('…');
        }
        text
    };
    runs.into_iter()
        .map(|(range, state)| Field {
            field: format!("bytes {:#x}..{:#x}", range.start, range.end),
            state,
            original: Some(hex(&base[range.clone()])),
            first: (state != FieldState::Second).then(|| hex(&a[range.clone()])),
            second: (state != FieldState::First).then(|| hex(&b[range.clone()])),
        })
        .collect()
}
