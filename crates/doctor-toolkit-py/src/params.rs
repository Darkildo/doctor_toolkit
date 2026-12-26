//! Parameter structures given as dicts. They are the library's own
//! structures: their JSON Schema checks the names of the keys, and
//! `python/doctor_toolkit/params.py` is generated from the same schemas
//! (`tools/gen_params.py`).

use std::collections::BTreeMap;

use doctor_toolkit::car::CarSpec;
use doctor_toolkit::dialogue::create::{Script, Start};
use doctor_toolkit::dialogue::edit::TreeEdit;
use doctor_toolkit::import::placement::Placement;
use doctor_toolkit::level::economy::VenueEconomy;
use doctor_toolkit::mission::MissionSpec;
use doctor_toolkit::mods::native::NativeSpec;
use doctor_toolkit::mods::{Incompatible, Relations};
use doctor_toolkit::npc::CharacterSpec;
use doctor_toolkit::outfit::{AllowVariant, NewPart};
use doctor_toolkit::scene::rigmap::{BoneChoice, RigReport};
use doctor_toolkit::state_ops::StateEdit;
use pyo3::prelude::*;
use schemars::{JsonSchema, Schema, schema_for};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{ResultExt, invalid};
use crate::util::{from_python, to_python};

/// What a mod says about other mods and the game.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ModRelations {
    /// Mods it needs: id → condition on the version (`">=1.2"`, `"*"`).
    pub depends: BTreeMap<String, String>,
    /// Mods it goes well with: id → condition on the version.
    pub recommends: BTreeMap<String, String>,
    /// Mods it does not work with: id → condition on the version.
    pub incompatible: BTreeMap<String, String>,
    /// Mods it is loaded after when both are installed.
    pub load_after: Vec<String>,
    /// Mods it is loaded before when both are installed.
    pub load_before: Vec<String>,
    /// Editions of the game it was tested on; any when empty.
    pub editions: Vec<String>,
    /// Condition on the version of the mod manager: the first that reads the mod
    /// when absent, none when empty.
    pub requires_manager: Option<String>,
}

impl ModRelations {
    pub fn into_relations(self) -> Relations {
        Relations {
            depends: self.depends,
            recommends: self.recommends,
            incompatible: self
                .incompatible
                .into_iter()
                .map(|(id, versions)| {
                    let reason = String::new();
                    (id, Incompatible { versions, reason })
                })
                .collect(),
            load_after: self.load_after,
            load_before: self.load_before,
            editions: self.editions,
            requires_manager: self.requires_manager,
            ..Relations::default()
        }
    }
}

/// Reads a dict as the structure `T`; `what` names it in errors. A key `T`
/// does not have is an error, so that a slip is not ignored.
pub fn structure<T: DeserializeOwned + JsonSchema>(
    value: &Bound<'_, PyAny>,
    what: &str,
) -> PyResult<T> {
    let value: Value = from_python(value, what)?;
    let schema = schema_for!(T);
    if let Some(problem) = unknown(schema.as_value(), schema.as_value(), &value, what) {
        return Err(invalid(problem));
    }
    serde_json::from_value(value).map_err(|e| invalid(format!("{what}: {e}")))
}

/// The structure of `value`, or the default one for `None`.
pub fn structure_or_default<T: DeserializeOwned + JsonSchema + Default>(
    value: Option<&Bound<'_, PyAny>>,
    what: &str,
) -> PyResult<T> {
    value.map_or_else(|| Ok(T::default()), |v| structure(v, what))
}

/// The first key of `value` that `schema` does not have, as a message.
fn unknown(root: &Value, schema: &Value, value: &Value, at: &str) -> Option<String> {
    if let Some(name) = schema["$ref"].as_str() {
        let target = root.pointer(name.trim_start_matches('#'))?;
        return unknown(root, target, value, at);
    }
    for list in ["anyOf", "oneOf"] {
        if let Some(variants) = schema[list].as_array() {
            // Fine when one of the variants knows every key; else what the
            // variant that fits best says.
            let mut problems = Vec::new();
            for v in variants.iter().filter(|v| fits(root, v, value)) {
                problems.push(unknown(root, &with_shared(root, schema, v), value, at)?);
            }
            return problems.into_iter().next();
        }
    }
    match value {
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, v)| unknown(root, &schema["items"], v, &format!("{at}[{i}]"))),
        Value::Object(map) => {
            let known = schema["properties"].as_object();
            let others = &schema["additionalProperties"];
            map.iter().find_map(|(key, v)| {
                let inner = format!("{at}.{key}");
                match known.and_then(|k| k.get(key)) {
                    Some(schema) => unknown(root, schema, v, &inner),
                    None if others.is_object() => unknown(root, others, v, &inner),
                    None if known.is_some() && others.as_bool() != Some(true) => {
                        let names: Vec<&str> = known
                            .into_iter()
                            .flatten()
                            .map(|(k, _)| k.as_str())
                            .collect();
                        Some(format!("{at} has no `{key}`; it has: {}", names.join(", ")))
                    }
                    None => None,
                }
            })
        }
        _ => None,
    }
}

/// A variant with the properties the structure has besides it (a flattened
/// enumeration, as the kind of a goal next to its text).
fn with_shared(root: &Value, schema: &Value, variant: &Value) -> Value {
    let Some(shared) = schema["properties"].as_object() else {
        return variant.clone();
    };
    let target = variant["$ref"]
        .as_str()
        .and_then(|name| root.pointer(name.trim_start_matches('#')));
    let mut out = target.unwrap_or(variant).clone();
    if out["properties"].is_object() {
        for (key, value) in shared {
            out["properties"][key] = value.clone();
        }
    }
    out
}

/// Whether the tags of a variant (properties with one constant) agree with
/// the value.
fn fits(root: &Value, schema: &Value, value: &Value) -> bool {
    if let Some(name) = schema["$ref"].as_str() {
        return root
            .pointer(name.trim_start_matches('#'))
            .is_none_or(|target| fits(root, target, value));
    }
    let kind = |name: &str| match value {
        Value::Null => name == "null",
        Value::Bool(_) => name == "boolean",
        Value::Number(_) => name == "number" || name == "integer",
        Value::String(_) => name == "string",
        Value::Array(_) => name == "array",
        Value::Object(_) => name == "object",
    };
    let right_type = match &schema["type"] {
        Value::String(name) => kind(name),
        Value::Array(names) => names.iter().filter_map(Value::as_str).any(kind),
        _ => true,
    };
    right_type
        && schema["properties"].as_object().is_none_or(|p| {
            p.iter()
                .filter(|(_, s)| s.get("const").is_some())
                .all(|(key, s)| value.get(key) == s.get("const"))
        })
        && schema["required"].as_array().is_none_or(|r| {
            !value.is_object()
                || r.iter()
                    .filter_map(Value::as_str)
                    .all(|key| value.get(key).is_some())
        })
}

/// Every structure a method takes as a dict, by the name of its type in
/// `params.py`.
fn schemas() -> Vec<(&'static str, Schema)> {
    vec![
        ("AllowVariant", schema_for!(AllowVariant)),
        ("CharacterSpec", schema_for!(CharacterSpec)),
        ("CarSpec", schema_for!(CarSpec)),
        ("DialogueEdit", schema_for!(TreeEdit)),
        ("DialogueScript", schema_for!(Script)),
        ("DialogueStart", schema_for!(Start)),
        ("MissionSpec", schema_for!(MissionSpec)),
        ("ModRelations", schema_for!(ModRelations)),
        ("NativeModules", schema_for!(NativeSpec)),
        ("NewPart", schema_for!(NewPart)),
        ("Placement", schema_for!(Placement)),
        ("BoneChoice", schema_for!(BoneChoice)),
        ("StateEdit", schema_for!(StateEdit)),
        ("VenueEconomy", schema_for!(VenueEconomy)),
    ]
}

/// The JSON Schemas of the structures methods take as dicts, by the name of
/// the type in `doctor_toolkit.params`, which is generated from them.
#[pyfunction]
fn param_schemas(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let map: BTreeMap<&str, Schema> = schemas().into_iter().collect();
    to_python(py, &map)
}

/// Writes the bone map an import used (`rig` of the summary of
/// `import_model` or `import_animation`) to a file: change it and give its
/// path as `skeleton={"map": path}`, for models and animations.
#[pyfunction]
fn save_bone_map(rig: &Bound<'_, PyAny>, path: std::path::PathBuf) -> PyResult<()> {
    let rig: RigReport = from_python(rig, "rig")?;
    rig.to_file().save(&path).py()
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(param_schemas, m)?)?;
    m.add_function(wrap_pyfunction!(save_bone_map, m)?)?;
    Ok(())
}
