//! Deltas of variable dictionaries: variables added and removed, and their
//! kind or starting value set, a variable addressed by the hash of its
//! record.
//!
//! ```json
//! {"format":1,"kind":"variabledictionary","ops":[
//!   {"op":"set","hash":"0266681f","name":"poi_active","field":"value","old":0,"value":1},
//!   {"op":"add","hash":"77d00001","name":"doctor_quest","kind":1,"value":0}
//! ]}
//! ```
//!
//! # No order and no numbers
//!
//! Nothing outside a dictionary names a variable by its place in it, so
//! records of several mods can go into one dictionary in any order (exe
//! 1.0.789.0). The loader `0x004423F0` copies the records one by one into
//! the table of the variable manager and looks each up by the hash of the
//! record with a linear search; objects find a variable by the same hash
//! when they are loaded (`0x004420F0`), Lua by the hash of its name
//! (`0x00442130`), and a save holds pairs of the hash and the value
//! (`0x00442550`, `0x004425A0`). The numbers objects keep are places in that
//! table, made anew at every load.
//!
//! Two things are shared by all mods. The table has room for 320 variables
//! (the game has 98) and a variable that does not fit is left out without a
//! word. And Lua finds the first variable with the hash of a name, so two
//! variables of one name are told as a conflict.

use serde::{Deserialize, Serialize};

use super::{Applied, Delta, FORMAT_1, Kind, Report, check_head, checked};
use crate::hash::string_id;
use crate::resource::simgroup::Hash32;
use crate::resource::variabledictionary::{Variable, VariableDictionary};
use crate::{Error, Result};

/// A delta of a variable dictionary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariablesDelta {
    pub format: u32,
    pub kind: Kind,
    pub ops: Vec<Op>,
}

/// A number of a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    /// The flags of the record: bit 0 puts the variable into saves.
    Kind,
    /// The starting value.
    Value,
}

impl Field {
    pub fn name(self) -> &'static str {
        match self {
            Self::Kind => "kind",
            Self::Value => "value",
        }
    }

    fn of(self, variable: &mut Variable) -> &mut u32 {
        match self {
            Self::Kind => &mut variable.kind,
            Self::Value => &mut variable.value,
        }
    }
}

/// One operation on a variable dictionary. The name is said in each for
/// people; the address is the hash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Sets one number of a variable.
    Set {
        hash: Hash32,
        name: String,
        field: Field,
        /// The number the author changed, so a change of the same one by
        /// something else can be told.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old: Option<u32>,
        value: u32,
    },
    /// Removes a variable.
    Remove { hash: Hash32, name: String },
    /// Adds a variable.
    Add {
        hash: Hash32,
        name: String,
        kind: u32,
        value: u32,
    },
}

fn target(name: &str, hash: Hash32) -> String {
    format!("variable {name} ({hash})")
}

impl Op {
    /// What the operation addresses, as the notes of [`apply`] name it.
    pub fn target(&self) -> String {
        match self {
            Self::Set {
                hash, name, field, ..
            } => format!("{}, {}", target(name, *hash), field.name()),
            Self::Remove { hash, name } | Self::Add { hash, name, .. } => target(name, *hash),
        }
    }
}

/// The delta that turns `base` into `mine`, or `None` when a variable was
/// renamed, or the delta does not give `mine` back byte for byte.
pub fn diff(base: &[u8], mine: &[u8]) -> Result<Option<VariablesDelta>> {
    let old = VariableDictionary::parse(base)?;
    let new = VariableDictionary::parse(mine)?;
    let find = |dict: &VariableDictionary, hash: Hash32| {
        dict.variables.iter().find(|v| v.hash == hash).cloned()
    };
    let mut ops = Vec::new();
    for was in old.variables.iter() {
        if find(&new, was.hash).is_none() {
            ops.push(Op::Remove {
                hash: was.hash,
                name: was.name.clone(),
            });
        }
    }
    let mut added = Vec::new();
    for is in &new.variables {
        let Some(mut was) = find(&old, is.hash) else {
            added.push(is);
            continue;
        };
        if was.name != is.name {
            return Ok(None);
        }
        let mut is = is.clone();
        for field in [Field::Kind, Field::Value] {
            let (before, after) = (*field.of(&mut was), *field.of(&mut is));
            if before != after {
                ops.push(Op::Set {
                    hash: is.hash,
                    name: is.name.clone(),
                    field,
                    old: Some(before),
                    value: after,
                });
            }
        }
    }
    // In the order of their names, which the dictionary keeps.
    added.sort_by_key(|v| v.name_offset);
    ops.extend(added.into_iter().map(|v| Op::Add {
        hash: v.hash,
        name: v.name.clone(),
        kind: v.kind,
        value: v.value,
    }));
    let delta = VariablesDelta {
        format: FORMAT_1,
        kind: Kind::Variables,
        ops,
    };
    Ok(match checked(Delta::Variables(delta), base, mine) {
        Some(Delta::Variables(delta)) => Some(delta),
        _ => None,
    })
}

/// Applies `delta` to the dictionary `base`.
///
/// A variable to set or remove that is not there is skipped and listed. Two
/// mods may add the same variable: with the same kind and value it is one
/// variable, with others the later mod's numbers are written and told as a
/// conflict. A hash taken by a variable of another name is an error: a save
/// and the objects of the two mods could not tell the variables apart.
pub fn apply(delta: &VariablesDelta, base: &[u8]) -> Result<Applied> {
    check_head(delta.format, delta.kind, Kind::Variables)?;
    let mut dict = VariableDictionary::parse(base)?;
    let mut last_name = dict
        .variables
        .iter()
        .map(|v| v.name_offset)
        .max()
        .unwrap_or(0);
    let mut report = Report::default();
    for (i, op) in delta.ops.iter().enumerate() {
        match op {
            Op::Set {
                hash,
                field,
                old,
                value,
                ..
            } => {
                let Some(variable) = dict.variables.iter_mut().find(|v| v.hash == *hash) else {
                    report.skip(i, op.target(), "the dictionary has no such variable");
                    continue;
                };
                let current = field.of(variable);
                if let Some(old) = old
                    && current != old
                    && current != value
                {
                    report.conflict(
                        i,
                        op.target(),
                        format!("it was {current}, not {old} as when the delta was made"),
                    );
                }
                *current = *value;
                report.applied();
            }
            Op::Remove { hash, .. } => match dict.variables.iter().position(|v| v.hash == *hash) {
                Some(at) => {
                    dict.variables.remove(at);
                    report.applied();
                }
                None => report.skip(i, op.target(), "the dictionary has no such variable"),
            },
            Op::Add {
                hash,
                name,
                kind,
                value,
            } => {
                if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic()) {
                    return Err(Error::InvalidArgument(format!(
                        "operation {}: `{}` is not a name of a variable",
                        i + 1,
                        name.escape_debug()
                    )));
                }
                if let Some(there) = dict.variables.iter_mut().find(|v| v.hash == *hash) {
                    if string_id(&there.name) != string_id(name) {
                        return Err(Error::InvalidArgument(format!(
                            "operation {} (variable {name}): its hash {hash} is that of the \
                             variable {}; one of the mods has to give its variable another hash",
                            i + 1,
                            there.name
                        )));
                    }
                    if (there.kind, there.value) != (*kind, *value) {
                        report.conflict(
                            i,
                            target(&there.name, *hash),
                            format!(
                                "it was there with kind {} and value {}, not {kind} and {value}",
                                there.kind, there.value
                            ),
                        );
                        (there.kind, there.value) = (*kind, *value);
                    }
                    report.applied();
                    continue;
                }
                // Told under the variable that was there, which is how the
                // mod that added it is found.
                if let Some(other) = dict
                    .variables
                    .iter()
                    .find(|v| string_id(&v.name) == string_id(name))
                {
                    report.conflict(
                        i,
                        target(&other.name, other.hash),
                        format!(
                            "another variable of this name is added with hash {hash}; the \
                             objects of each mod use their own, a Lua script finds only one"
                        ),
                    );
                }
                last_name = last_name.saturating_add(1);
                dict.variables.push(Variable {
                    name: name.clone(),
                    hash: *hash,
                    kind: *kind,
                    value: *value,
                    name_offset: last_name,
                });
                report.applied();
            }
        }
    }
    let data = if report.any_applied() {
        dict.variables.sort_by_key(|v| v.hash.0);
        dict.encode()
    } else {
        base.to_vec()
    };
    Ok(report.finish(data))
}
