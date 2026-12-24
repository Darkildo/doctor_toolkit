//! Which meshes of a metamodel an import replaces.
//!
//! A metamodel is one object with several states: intact and destroyed
//! (conditions on `health`), open and closed (`bldgState`), near and far
//! (`distance`, or a state per level of detail without conditions). Most
//! states have meshes of their own, and one state may draw several. A model
//! file is one of them: by default the **intact** object as it stands before
//! anything happens to it, at every distance ([`StateChoice::Intact`]); the
//! meshes of the other states stay the game's and the import names them.

use std::collections::BTreeSet;
use std::str::FromStr;

use serde::Serialize;

use crate::resource::hkx::{TYPE_HKX, TYPE_HKX_REFERENCE};
use crate::resource::mesh::TYPE_MESH;
use crate::resource::metamodel::{
    Condition, MetaModel, OP_AND_OR_EQ, OP_EQ, OP_GE, OP_GT, OP_LE, OP_LT, OP_NEQ, PropValue, State,
};
use crate::{Error, Result};

/// The states of a metamodel whose model an import replaces.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum StateChoice {
    /// [`Self::Intact`] when a model of the game is replaced; [`Self::All`]
    /// for a new model set, which has no other states of its own yet.
    #[default]
    Auto,
    /// The object before any damage, at every distance.
    Intact,
    /// Every mesh of the metamodel: also the destroyed, open or damaged
    /// object gets the new geometry.
    All,
    /// The states with these names (any case).
    Named(Vec<String>),
}

impl StateChoice {
    /// The choice with [`Self::Auto`] settled, for a replacement or a new
    /// model set.
    pub fn settled(&self, new_set: bool) -> Self {
        match self {
            Self::Auto if new_set => Self::All,
            Self::Auto => Self::Intact,
            choice => choice.clone(),
        }
    }

    /// Reads an optional parameter: nothing is [`Self::Auto`].
    pub fn parse(text: Option<&str>) -> Result<Self> {
        text.unwrap_or("").parse()
    }
}

impl FromStr for StateChoice {
    type Err = Error;

    /// `auto` (or nothing), `intact`, `all`, or state names separated by
    /// commas.
    fn from_str(text: &str) -> Result<Self> {
        let names: Vec<String> = text
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(match names.as_slice() {
            [] => Self::Auto,
            [one] if one.eq_ignore_ascii_case("auto") => Self::Auto,
            [one] if one.eq_ignore_ascii_case("intact") => Self::Intact,
            [one] if one.eq_ignore_ascii_case("all") => Self::All,
            _ => Self::Named(names),
        })
    }
}

impl std::fmt::Display for StateChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auto => f.write_str("auto"),
            Self::Intact => f.write_str("intact"),
            Self::All => f.write_str("all"),
            Self::Named(names) => f.write_str(&names.join(",")),
        }
    }
}

/// A state of the target with a model, for the summary of an import.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StateReport {
    pub name: String,
    /// When the game shows it (`health ≤ 0`); empty: always.
    pub conditions: String,
    /// Its meshes (workspace keys).
    pub meshes: Vec<String>,
    /// Whether the import replaces its model.
    pub replaced: bool,
}

/// A state with meshes: indices of [`MetaModel::resources`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StateMeshes {
    pub name: String,
    pub conditions: String,
    /// Every mesh the state draws, without minimap pictures.
    pub meshes: Vec<usize>,
    pub chosen: bool,
    /// The object before any damage ([`StateChoice::Intact`]).
    pub intact: bool,
    /// The nearest camera distance the state is shown at (0 without a
    /// condition on `distance`).
    pub near: f64,
    /// The highest `health` the state is shown at (infinity without one).
    pub health: f64,
    /// Its collision (`ids` of the resource references).
    pub collisions: Vec<[u32; 4]>,
}

/// The meshes of the states of `meta`, the chosen states marked.
///
/// Parts drawn on the minimap only (`MinimapPart`) are left out: a model
/// file does not stand for them. An unknown name of [`StateChoice::Named`]
/// is an error that lists the names there are.
pub(crate) fn states(meta: &MetaModel, choice: &StateChoice) -> Result<Vec<StateMeshes>> {
    let with_meshes: Vec<(&State, Vec<usize>)> = meta
        .states
        .iter()
        .filter_map(|s| {
            let meshes = meshes_of(meta, s);
            (!meshes.is_empty()).then_some((s, meshes))
        })
        .collect();
    if let StateChoice::Named(names) = choice {
        for name in names {
            if !with_meshes
                .iter()
                .any(|(s, _)| s.name.eq_ignore_ascii_case(name))
            {
                let known: BTreeSet<&str> =
                    with_meshes.iter().map(|(s, _)| s.name.as_str()).collect();
                return Err(Error::InvalidArgument(format!(
                    "the metamodel has no state `{name}` with a mesh; it has {}",
                    known.into_iter().collect::<Vec<_>>().join(", ")
                )));
            }
        }
    }
    let intact = intact(meta, &with_meshes);
    Ok(with_meshes
        .into_iter()
        .zip(intact)
        .map(|((state, meshes), intact)| StateMeshes {
            name: state.name.clone(),
            conditions: describe(meta, state),
            meshes,
            intact,
            near: conditions(meta, state)
                .filter(|c| is_variable(meta, c, "distance"))
                .filter(|c| matches!(c.operator, OP_GT | OP_GE | OP_EQ))
                .map(|c| value(meta, c))
                .fold(0.0, f64::max),
            health: highest_health(meta, state),
            collisions: collisions_of(meta, state),
            chosen: match choice {
                StateChoice::Auto | StateChoice::Intact => intact,
                StateChoice::All => true,
                StateChoice::Named(names) => {
                    names.iter().any(|n| n.eq_ignore_ascii_case(&state.name))
                }
            },
        })
        .collect())
}

/// The resources only states other than the chosen ones refer to (`ids`):
/// their collision stays with them.
pub(crate) fn only_elsewhere(meta: &MetaModel, chosen: &[StateMeshes]) -> Vec<[u32; 4]> {
    let chosen: BTreeSet<&str> = chosen
        .iter()
        .filter(|s| s.chosen)
        .map(|s| s.name.as_str())
        .collect();
    let of = |here: bool| -> BTreeSet<usize> {
        meta.states
            .iter()
            .filter(|s| chosen.contains(s.name.as_str()) == here)
            .flat_map(|s| resources_of(meta, s, |_| true))
            .collect()
    };
    let (here, elsewhere) = (of(true), of(false));
    elsewhere
        .difference(&here)
        .filter_map(|&r| meta.resources.get(r))
        .map(|r| r.ids.map(|h| h.0))
        .collect()
}

fn resources_of<'a>(
    meta: &'a MetaModel,
    state: &'a State,
    keep: impl Fn(&str) -> bool + 'a,
) -> impl Iterator<Item = usize> + 'a {
    state
        .parts
        .iter()
        .filter_map(|&p| meta.parts.get(p))
        .filter(move |p| keep(&p.type_name))
        .flat_map(|p| &p.properties)
        .filter_map(|&p| match meta.properties.get(p)?.value {
            PropValue::Resource(r) => Some(r),
            _ => None,
        })
}

fn collisions_of(meta: &MetaModel, state: &State) -> Vec<[u32; 4]> {
    let mut out: Vec<[u32; 4]> = Vec::new();
    for r in resources_of(meta, state, |_| true) {
        if let Some(r) = meta.resources.get(r)
            && matches!(r.type_id.0, TYPE_HKX | TYPE_HKX_REFERENCE)
            && !out.contains(&r.ids.map(|h| h.0))
        {
            out.push(r.ids.map(|h| h.0));
        }
    }
    out
}

/// The highest `health` a state is shown at.
fn highest_health(meta: &MetaModel, state: &State) -> f64 {
    conditions(meta, state)
        .filter(|c| is_variable(meta, c, "health"))
        .filter(|c| matches!(c.operator, OP_LT | OP_LE | OP_EQ))
        .map(|c| value(meta, c))
        .fold(f64::INFINITY, f64::min)
}

fn meshes_of(meta: &MetaModel, state: &State) -> Vec<usize> {
    let mut out = Vec::new();
    for r in resources_of(meta, state, |part| part != "MinimapPart") {
        if meta
            .resources
            .get(r)
            .is_some_and(|r| r.type_id.0 == TYPE_MESH)
            && !out.contains(&r)
        {
            out.push(r);
        }
    }
    out
}

fn conditions<'a>(meta: &'a MetaModel, state: &'a State) -> impl Iterator<Item = &'a Condition> {
    state
        .conditions
        .iter()
        .filter_map(|&c| meta.conditions.get(c))
}

/// The value of a condition as a number, by the kind of its variable.
fn value(meta: &MetaModel, c: &Condition) -> f64 {
    match meta.variables.get(c.variable).map(|v| v.kind) {
        Some(4) => f64::from(f32::from_bits(c.value)),
        _ => f64::from(c.value as i32),
    }
}

fn is_variable(meta: &MetaModel, c: &Condition, name: &str) -> bool {
    meta.variables
        .get(c.variable)
        .is_some_and(|v| v.name.eq_ignore_ascii_case(name))
}

/// Which of `states` show the object before any damage: the state whose
/// `health` reaches highest (the first of several), and with it every state
/// that holds under the same circumstances, whatever the distance.
fn intact(meta: &MetaModel, states: &[(&State, Vec<usize>)]) -> Vec<bool> {
    let mut base: Option<(&State, f64)> = None;
    for (state, _) in states {
        let health = highest_health(meta, state);
        if base.is_none_or(|(_, best)| health > best) {
            base = Some((state, health));
        }
    }
    let Some((base, _)) = base else {
        return Vec::new();
    };
    // A value of every variable the base state asks about, that it accepts.
    let mut world: Vec<Option<f64>> = vec![None; meta.variables.len()];
    for (v, known) in world.iter_mut().enumerate() {
        let of: Vec<&Condition> = conditions(meta, base).filter(|c| c.variable == v).collect();
        let limit = |operators: [u32; 2]| {
            of.iter()
                .filter(move |c| operators.contains(&c.operator))
                .map(|c| (value(meta, c), c.operator))
        };
        let exact = of.iter().find(|c| c.operator == OP_EQ);
        let high = limit([OP_LE, OP_LT]).min_by(|a, b| a.0.total_cmp(&b.0));
        let low = limit([OP_GE, OP_GT]).max_by(|a, b| a.0.total_cmp(&b.0));
        *known = match (exact, high, low) {
            (Some(c), _, _) => Some(value(meta, c)),
            (_, Some((v, OP_LE)), _) => Some(v),
            (_, Some((h, _)), Some((l, _))) => Some((h + l) / 2.0),
            (_, Some((h, _)), None) => Some(h - 1.0),
            (_, None, Some((l, _))) => Some(l + 1.0),
            _ => None,
        };
    }
    states
        .iter()
        .map(|(state, _)| {
            std::ptr::eq(*state, base)
                || conditions(meta, state)
                    .filter(|c| !is_variable(meta, c, "distance"))
                    .all(|c| {
                        let Some(now) = world.get(c.variable).copied().flatten() else {
                            return false;
                        };
                        let v = value(meta, c);
                        match c.operator {
                            OP_GT => now > v,
                            OP_LT => now < v,
                            OP_GE => now >= v,
                            OP_LE => now <= v,
                            OP_EQ => now == v,
                            OP_NEQ => now != v,
                            // A state passed through on the way to another.
                            OP_AND_OR_EQ => false,
                            _ => false,
                        }
                    })
        })
        .collect()
}

/// The conditions of a state in words of the format: `health ≤ 0`.
fn describe(meta: &MetaModel, state: &State) -> String {
    conditions(meta, state)
        .map(|c| {
            let name = meta
                .variables
                .get(c.variable)
                .map_or("?", |v| v.name.as_str());
            let operator = match c.operator {
                OP_GT => ">",
                OP_LT => "<",
                OP_GE => "≥",
                OP_LE => "≤",
                OP_EQ => "=",
                OP_NEQ => "≠",
                _ => "&",
            };
            format!("{name} {operator} {}", value(meta, c))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::metamodel::{Part, Property, ResourceRef, Variable};
    use crate::resource::simgroup::Hash32;

    /// A state: name, conditions (variable, operator, value) and parts
    /// (type, mesh number).
    type Shape<'a> = (&'a str, &'a [(&'a str, u32, f32)], &'a [(&'a str, usize)]);

    fn metamodel(shapes: &[Shape<'_>]) -> MetaModel {
        let mut meta = MetaModel {
            version: 14,
            ids: [0; 4],
            header: [0; 5],
            resources: (0..8)
                .map(|i| ResourceRef {
                    hash: Hash32(0),
                    id: Hash32(i),
                    type_id: Hash32(TYPE_MESH),
                    type_name: None,
                    ids: [Hash32(i); 4],
                })
                .collect(),
            states: Vec::new(),
            variables: Vec::new(),
            properties: Vec::new(),
            conditions: Vec::new(),
            parts: Vec::new(),
            sub_objects: Vec::new(),
        };
        for (name, when, parts) in shapes {
            let mut state = State {
                type_hash: 0,
                type_name: "State".into(),
                name: (*name).into(),
                guid: crate::resource::simgroup::Guid([0; 16]),
                flags: 0,
                properties: Vec::new(),
                parts: Vec::new(),
                conditions: Vec::new(),
            };
            for (variable, operator, value) in *when {
                let variable = meta
                    .variables
                    .iter()
                    .position(|v| v.name == *variable)
                    .unwrap_or_else(|| {
                        meta.variables.push(Variable {
                            name: (*variable).into(),
                            hash: Hash32(0),
                            kind: 4,
                        });
                        meta.variables.len() - 1
                    });
                state.conditions.push(meta.conditions.len());
                meta.conditions.push(Condition {
                    value: value.to_bits(),
                    variable,
                    operator: *operator,
                });
            }
            for (kind, mesh) in *parts {
                state.parts.push(meta.parts.len());
                meta.parts.push(Part {
                    type_hash: 0,
                    type_name: (*kind).into(),
                    name: "P".into(),
                    guid: crate::resource::simgroup::Guid([0; 16]),
                    flags: 0,
                    properties: vec![meta.properties.len()],
                });
                meta.properties.push(Property {
                    name: "Model".into(),
                    hash: Hash32(0),
                    class: (*kind).into(),
                    index: 0,
                    type_flag: 0x20,
                    value: PropValue::Resource(*mesh),
                });
            }
            meta.states.push(state);
        }
        meta
    }

    fn chosen(meta: &MetaModel, choice: &str) -> Vec<String> {
        states(meta, &choice.parse().unwrap())
            .unwrap()
            .into_iter()
            .filter(|s| s.chosen)
            .map(|s| s.name)
            .collect()
    }

    #[test]
    fn the_intact_state_is_the_one_with_health_left() {
        let part = |mesh| [("ModelPart", mesh)];
        let meta = metamodel(&[
            ("Wreck", &[("health", OP_LE, 0.0)], &part(1)),
            (
                "Dented",
                &[("health", OP_GE, 1.0), ("health", OP_LE, 50.0)],
                &part(2),
            ),
            (
                "Whole",
                &[("health", OP_GE, 51.0), ("health", OP_LE, 100.0)],
                &part(0),
            ),
        ]);
        assert_eq!(chosen(&meta, "intact"), ["Whole"]);
        assert_eq!(chosen(&meta, "all"), ["Wreck", "Dented", "Whole"]);
        assert_eq!(chosen(&meta, "wreck, dented"), ["Wreck", "Dented"]);
        let all = states(&meta, &StateChoice::Intact).unwrap();
        assert_eq!(all[0].conditions, "health ≤ 0");
        let error = states(&meta, &"burnt".parse().unwrap()).unwrap_err();
        assert!(
            error.to_string().contains("Dented, Whole, Wreck"),
            "{error}"
        );
        // The wreck keeps its own resources.
        assert_eq!(only_elsewhere(&meta, &all), [[1; 4], [2; 4]]);
    }

    #[test]
    fn levels_of_detail_are_one_object() {
        let part = |mesh| [("ModelPart", mesh)];
        let meta = metamodel(&[
            (
                "Near",
                &[
                    ("health", OP_GE, 1.0),
                    ("distance", OP_GE, 0.0),
                    ("distance", OP_LE, 50.0),
                ],
                &part(0),
            ),
            (
                "Far",
                &[("health", OP_GE, 1.0), ("distance", OP_GE, 50.0)],
                &part(1),
            ),
            ("Ruin", &[("health", OP_LE, 0.0)], &part(2)),
        ]);
        assert_eq!(chosen(&meta, "intact"), ["Near", "Far"]);
        // States without conditions (High, Med, Low) show the same object.
        let meta = metamodel(&[("High", &[], &part(0)), ("Low", &[], &part(1))]);
        assert_eq!(chosen(&meta, ""), ["High", "Low"]);
    }

    #[test]
    fn other_variables_keep_the_value_of_the_first_state() {
        let part = |mesh| [("ModelPart", mesh)];
        let whole = ("health", OP_GE, 1.0);
        let meta = metamodel(&[
            (
                "Closed",
                &[whole, ("bldgState", OP_EQ, 0.0)],
                &[("MinimapPart", 5), ("ModelPart", 0)],
            ),
            ("Open", &[whole, ("bldgState", OP_EQ, 1.0)], &part(1)),
            (
                "Closing",
                &[whole, ("stateLeaving", OP_AND_OR_EQ, 1.0)],
                &part(2),
            ),
        ]);
        let all = states(&meta, &StateChoice::Intact).unwrap();
        assert_eq!(chosen(&meta, "intact"), ["Closed"]);
        assert_eq!(all[0].meshes, [0], "the minimap picture is not the model");
    }
}
