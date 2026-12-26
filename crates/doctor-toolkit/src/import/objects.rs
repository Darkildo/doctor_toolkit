//! Which mesh of the game an object of a model file is for.
//!
//! A metamodel shows a mesh of its own for the intact and the destroyed
//! object, for far distances, and sometimes several at once. One model file
//! can hold all of them: the name of an object says where it goes, after an
//! `@`:
//!
//! | Name | The object is |
//! |---|---|
//! | `pump` | the model for the states of the import (the intact object unless others are chosen) that no other object of the file is for |
//! | `pump@State_destroyed` | the model of the state `State_destroyed` |
//! | `pump@State#2` | the second mesh of a state that draws several |
//! | `pump@intact`, `pump@destroyed` | the model before any damage, and the most damaged one, whatever the states are called |
//! | `pump@lod0`, `pump@lod1`… | the intact object from near to far |
//! | `pump@collision`, `UCX_pump` | collision, not drawn; `pump@State_destroyed+collision` is that of one state |
//! | `pump@skip` | not for the game: left out |
//!
//! A state whose own name is one of these words wins over the word. Names
//! are compared in any case. The `.001` that Blender adds to a repeated name
//! is ignored; where a format allows only letters and digits in names (USD),
//! `_AT_` stands for `@` and `_N_` for `#`.
//!
//! The export of a metamodel ([`crate::export::metamodel`]) writes the same
//! names, so an exported file comes back to the meshes it was made of.
//! Meshes no object is for stay as they are. A state or level the target lacks
//! is an error, unless the import may add it ([`super::new_states`]).

use serde::Serialize;

use super::states::{self, StateChoice, StateMeshes};
use crate::resource::metamodel::MetaModel;
use crate::scene::Scene;
use crate::{Error, Result};

/// What stands before the tag in an object name.
pub const MARK: char = '@';
const MARK_WORD: &str = "_AT_";
const NUMBER_WORD: &str = "_N_";
/// The tag of collision objects.
pub const COLLISION: &str = "collision";
/// The tag of objects that are left out.
pub const SKIP: &str = "skip";

/// The name an object of the export gets: `name@state`, with the number of
/// the mesh when the state draws several.
pub fn tagged(name: &str, state: &str, nth: Option<usize>) -> String {
    match nth {
        Some(n) => format!("{name}{MARK}{state}#{n}"),
        None => format!("{name}{MARK}{state}"),
    }
}

/// An object name without the number Blender adds to a repeated one.
fn without_copy_number(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, digits)) if digits.len() >= 3 && digits.bytes().all(|b| b.is_ascii_digit()) => {
            stem
        }
        _ => name,
    }
}

/// The tag of an object name, `None` without one.
pub fn tag_of(name: &str) -> Option<String> {
    let name = without_copy_number(name.trim());
    if let Some((_, tag)) = name.rsplit_once(MARK) {
        let tag = without_copy_number(tag.trim());
        return (!tag.is_empty()).then(|| tag.to_owned());
    }
    if let Some((_, tag)) = name.rsplit_once(MARK_WORD) {
        return (!tag.is_empty()).then(|| tag.replace(NUMBER_WORD, "#"));
    }
    // The prefixes other engines take convex collision by.
    let prefix = name.get(..4)?;
    ["UCX_", "UBX_"]
        .iter()
        .any(|p| prefix.eq_ignore_ascii_case(p))
        .then(|| COLLISION.to_owned())
}

/// A name without its tag, for the parts of the mesh in the game; the number
/// a reader gives the parts of one object stays (`pump@State.2` → `pump.2`).
pub fn untagged(name: &str) -> String {
    let Some(at) = name.rfind(MARK).or_else(|| name.rfind(MARK_WORD)) else {
        return name.to_owned();
    };
    let stem = name[..at].trim_end();
    let number = name.rfind('.').filter(|&dot| {
        dot > at && dot + 1 < name.len() && name[dot + 1..].bytes().all(|b| b.is_ascii_digit())
    });
    match (stem.is_empty(), number) {
        (true, _) => name.to_owned(),
        (false, Some(dot)) => format!("{stem}{}", &name[dot..]),
        (false, None) => stem.to_owned(),
    }
}

/// A name for a format that allows letters, digits and `_` only.
pub(crate) fn plain_name(name: &str) -> String {
    match name.rsplit_once(MARK) {
        Some((stem, tag)) => format!("{stem}{MARK_WORD}{}", tag.replace('#', NUMBER_WORD)),
        None => name.to_owned(),
    }
}

/// An object of a model file and what its name says it is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileObject {
    pub name: String,
    /// The tag of its name, or the one the import was given for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub triangles: usize,
}

/// The objects of a model file with their tags; `assigned` are `(object,
/// tag)` pairs that go before the names (an empty tag or `auto`: none).
pub fn of_scene(scene: &Scene, assigned: &[(String, String)]) -> Vec<FileObject> {
    let mut out: Vec<FileObject> = Vec::new();
    for part in &scene.parts {
        let triangles = part.geometry.triangles.len();
        match out.iter_mut().find(|o| o.name == part.object) {
            Some(o) => o.triangles += triangles,
            None => out.push(FileObject {
                name: part.object.clone(),
                tag: tag_for(&part.object, assigned),
                triangles,
            }),
        }
    }
    out
}

/// The tag of an object: the one it was given, else that of its name.
fn tag_for(object: &str, assigned: &[(String, String)]) -> Option<String> {
    let given = assigned
        .iter()
        .rev()
        .find(|(name, _)| name == object)
        .or_else(|| {
            assigned
                .iter()
                .rev()
                .find(|(name, _)| name.eq_ignore_ascii_case(&untagged(object)))
        });
    match given {
        Some((_, tag)) => {
            let tag = tag.trim().trim_start_matches(MARK);
            (!tag.is_empty() && !tag.eq_ignore_ascii_case("auto")).then(|| tag.to_owned())
        }
        None => tag_of(object),
    }
}

/// Reads `object=tag`.
pub fn parse_assignment(text: &str) -> Result<(String, String)> {
    text.rsplit_once('=')
        .map(|(o, t)| (o.trim().to_owned(), t.trim().to_owned()))
        .filter(|(o, _)| !o.is_empty())
        .ok_or_else(|| {
            Error::InvalidArgument(format!(
                "`{text}`: write <object of the file>=<state, lod1, destroyed, collision or skip>"
            ))
        })
}

/// What a tag means for a model of the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Use {
    /// The states of the import nothing else is for.
    Default,
    /// This mesh (a place in the list of meshes given to [`resolve`]).
    Mesh(usize),
    /// Collision of one state (its name), or of the default ones.
    Collision(Option<String>),
    /// This state the target lacks ([`super::new_states`]).
    New(usize),
    /// Collision of such a state.
    NewCollision(usize),
    Skip,
}

/// Whether a tag (without `+collision`) stands for something the target has.
pub(crate) fn is_known(tag: &str, states: &[StateMeshes]) -> bool {
    let tag = tag.trim();
    let named = |name: &str| {
        states
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(name.trim()))
    };
    named(tag)
        || tag.rsplit_once('#').is_some_and(|(name, _)| named(name))
        || tag.eq_ignore_ascii_case(SKIP)
        || tag.eq_ignore_ascii_case(COLLISION)
        || word_state(tag, states).is_some()
}

/// Reads a tag against the states of the target. `meshes` gives the meshes a
/// state draws (`None` for one that is not in the stream) and `main` picks
/// the state's main one.
pub(crate) fn resolve(
    tag: Option<&str>,
    object: &str,
    states: &[StateMeshes],
    meshes: &dyn Fn(&StateMeshes) -> Vec<Option<usize>>,
    main: &dyn Fn(&StateMeshes) -> Option<usize>,
) -> Result<Use> {
    let Some(tag) = tag else {
        return Ok(Use::Default);
    };
    let named = |name: &str| {
        states
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name.trim()))
    };
    let bad = |what: String| {
        let list: Vec<String> = slots(states).into_iter().map(|s| s.tag).collect();
        Error::InvalidArgument(format!(
            "object `{object}` is for `{tag}`: {what}. It can be for {}. Rename the object, or \
             give it a place of its own in the import (`skip` leaves it out), or let the import \
             add states the model does not have",
            if list.is_empty() {
                "`collision` or `skip`".to_owned()
            } else {
                format!("{}, `collision` or `skip`", list.join(", "))
            }
        ))
    };
    let mesh_of = |state: &StateMeshes, nth: Option<usize>| -> Result<Use> {
        let found = match nth {
            None => main(state),
            Some(n) => {
                let all = meshes(state);
                *n.checked_sub(1).and_then(|i| all.get(i)).ok_or_else(|| {
                    bad(format!(
                        "the state `{}` draws {} mesh(es)",
                        state.name,
                        all.len()
                    ))
                })?
            }
        };
        found
            .map(Use::Mesh)
            .ok_or_else(|| bad("its mesh is not in the stream of the model".into()))
    };
    if let Some(state) = named(tag) {
        return mesh_of(state, None);
    }
    if let Some((name, n)) = tag.rsplit_once('#')
        && let Ok(n) = n.trim().parse::<usize>()
        && let Some(state) = named(name)
    {
        return mesh_of(state, Some(n));
    }
    if tag.eq_ignore_ascii_case(SKIP) {
        return Ok(Use::Skip);
    }
    if tag.eq_ignore_ascii_case(COLLISION) {
        return Ok(Use::Collision(None));
    }
    if let Some((name, word)) = tag.rsplit_once('+')
        && word.trim().eq_ignore_ascii_case(COLLISION)
    {
        return named(name)
            .or_else(|| word_state(name, states))
            .map(|s| Use::Collision(Some(s.name.clone())))
            .ok_or_else(|| bad(format!("the model has no state `{}`", name.trim())));
    }
    match word_state(tag, states) {
        Some(state) => mesh_of(state, None),
        None => Err(bad("the model has no such state".into())),
    }
}

/// The state `intact`, `destroyed` or `lod<n>` stands for.
fn word_state<'a>(word: &str, states: &'a [StateMeshes]) -> Option<&'a StateMeshes> {
    let word = word.trim().to_ascii_lowercase();
    let levels = levels(states);
    if word == "intact" {
        return levels.first().copied();
    }
    if word == "destroyed" {
        return destroyed(states);
    }
    let n: usize = word.strip_prefix("lod")?.parse().ok()?;
    levels.get(n).copied()
}

/// The states of the intact object from near to far.
pub(crate) fn levels(states: &[StateMeshes]) -> Vec<&StateMeshes> {
    let mut out: Vec<&StateMeshes> = states.iter().filter(|s| s.intact).collect();
    out.sort_by(|a, b| a.near.total_cmp(&b.near));
    out
}

/// The most damaged state, the nearest of its distances.
fn destroyed(states: &[StateMeshes]) -> Option<&StateMeshes> {
    states
        .iter()
        .filter(|s| !s.intact && s.health.is_finite())
        .min_by(|a, b| {
            a.health
                .total_cmp(&b.health)
                .then(a.near.total_cmp(&b.near))
        })
}

/// A place an object can be for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Slot {
    /// What to write after the `@` (or to assign).
    pub tag: String,
    /// When the game shows it.
    pub conditions: String,
    /// The general word for it: `intact`, `destroyed`, `lod1`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// The general words for its state, also when it has several meshes.
    #[serde(skip)]
    pub words: Vec<String>,
}

/// The places objects can be for, in the order of the states: a mesh of a
/// state each.
pub(crate) fn slots(states: &[StateMeshes]) -> Vec<Slot> {
    let levels = levels(states);
    let destroyed = destroyed(states).map(|s| s.name.as_str());
    let mut out = Vec::new();
    for state in states {
        let mut also = Vec::new();
        if let Some(n) = levels.iter().position(|s| s.name == state.name) {
            if n == 0 {
                also.push("intact".to_owned());
            }
            if levels.len() > 1 {
                also.push(format!("lod{n}"));
            }
        }
        if destroyed == Some(state.name.as_str()) {
            also.push("destroyed".to_owned());
        }
        for n in 1..=state.meshes.len() {
            out.push(Slot {
                tag: if state.meshes.len() == 1 {
                    state.name.clone()
                } else {
                    format!("{}#{n}", state.name)
                },
                conditions: state.conditions.clone(),
                // The words stand for the main mesh of a state.
                also: if state.meshes.len() == 1 {
                    also.clone()
                } else {
                    Vec::new()
                },
                words: also.clone(),
            });
        }
    }
    out
}

/// The places objects of a file can be for in a metamodel (its data).
pub fn slots_of(metamodel: &[u8]) -> Result<Vec<Slot>> {
    let meta = MetaModel::parse(metamodel)?;
    Ok(slots(&states::states(&meta, &StateChoice::Intact)?))
}

/// What the import did with an object of the file, for the summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObjectReport {
    pub object: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// The meshes it is part of (workspace keys, of the target's stream).
    pub meshes: Vec<String>,
    /// It is collision, not drawn.
    pub collision: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_what_an_object_is_for() {
        for (name, tag) in [
            ("pump", None),
            ("pump.001", None),
            ("pump_LOD1", None),
            ("pump@State", Some("State")),
            ("pump@State_destroyed.001", Some("State_destroyed")),
            ("pump.001@State", Some("State")),
            ("pump@State#2", Some("State#2")),
            ("pump_AT_State_N_2", Some("State#2")),
            ("pump@", None),
            ("UCX_pump_01", Some("collision")),
            ("ucx_pump", Some("collision")),
            ("Укр", None),
        ] {
            assert_eq!(tag_of(name).as_deref(), tag, "{name}");
        }
        assert_eq!(plain_name("pump@State#2"), "pump_AT_State_N_2");
        assert_eq!(tagged("pump", "State", Some(2)), "pump@State#2");
        assert_eq!(untagged("pump_rec0@State"), "pump_rec0");
        assert_eq!(untagged("pump@State.2"), "pump.2");
        assert_eq!(untagged("@State"), "@State");
    }

    #[test]
    fn an_assignment_goes_before_the_name() {
        let given = [
            ("a@State".to_owned(), "skip".to_owned()),
            ("b".to_owned(), "@lod1".to_owned()),
            ("c@State".to_owned(), "auto".to_owned()),
        ];
        assert_eq!(tag_for("a@State", &given).as_deref(), Some("skip"));
        assert_eq!(tag_for("b", &given).as_deref(), Some("lod1"));
        assert_eq!(tag_for("b@State", &given).as_deref(), Some("lod1"));
        assert_eq!(tag_for("c@State", &given), None);
        assert_eq!(tag_for("d@State", &given).as_deref(), Some("State"));
        assert_eq!(
            parse_assignment("a=b@State = lod1").unwrap(),
            ("a=b@State".to_owned(), "lod1".to_owned())
        );
        assert!(parse_assignment("lod1").is_err());
        assert!(parse_assignment("=lod1").is_err());
    }
}
