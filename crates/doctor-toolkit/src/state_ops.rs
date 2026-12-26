//! The states of a metamodel as a person works with them: what there is and
//! when the game shows it, and adding, removing, renaming and moving states
//! in a workspace. An import adds states with a model of their own
//! ([`crate::import::new_states`]); here a new state shows what the state it
//! is like shows.

use serde::{Deserialize, Serialize};

use crate::game::{GameInstance, ResourceIndex};
use crate::resource::logic::TYPE_METAMODEL;
use crate::resource::mesh::TYPE_MESH;
use crate::resource::metamodel::{MetaModel, PropValue};
use crate::resource::metamodel_states::{NewState, When};
use crate::workspace::{ResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result};

/// One state of a metamodel.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StateInfo {
    pub name: String,
    /// Parts shown for a moment when the object goes from state to state.
    pub transition: bool,
    /// `health=1-50`, for every variable the state looks at.
    pub when: Vec<String>,
    /// The types of its parts.
    pub parts: Vec<String>,
    /// Keys of its meshes, without the stream.
    pub meshes: Vec<String>,
}

/// A change of the states. States are named; a name several states have is
/// refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StateEdit {
    /// A new state with the parts of `like`, shown when `when` holds (and the
    /// other conditions of `like`). The states drawn in its place make room.
    Add {
        name: String,
        like: String,
        /// `health=1-50`, `distance=60-`.
        when: Vec<String>,
    },
    /// Removes a state, with the parts nothing else uses.
    Remove {
        state: String,
    },
    Rename {
        state: String,
        to: String,
    },
    /// When a state is shown: the ranges given, all others as they are.
    When {
        state: String,
        when: Vec<String>,
    },
    /// Parts of `like` for the moment the object goes from one of the states
    /// `from` to one of `to`.
    Transition {
        name: String,
        like: String,
        from: Vec<String>,
        to: Vec<String>,
    },
}

/// What [`edit`] did, or would do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatesReport {
    /// The metamodel and its copies that change.
    pub changed: Vec<String>,
    /// What else changed: the states that made room.
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
    /// The states after it.
    pub states: Vec<StateInfo>,
}

/// The states of a metamodel.
pub fn list(meta: &MetaModel) -> Vec<StateInfo> {
    (meta.states.iter().enumerate())
        .map(|(i, s)| StateInfo {
            name: s.name.clone(),
            transition: meta.is_transition(i),
            when: meta.when(i).iter().map(written).collect(),
            parts: (s.parts.iter())
                .map(|&p| meta.parts[p].type_name.clone())
                .collect(),
            meshes: meshes(meta, i),
        })
        .collect()
}

/// `health=1-50`, as [`When::parse`] reads it.
pub fn written(w: &When) -> String {
    if w.from == w.to {
        format!("{}={}", w.variable, w.from)
    } else if w.to.is_finite() {
        format!("{}={}-{}", w.variable, w.from, w.to)
    } else {
        format!("{}={}-", w.variable, w.from)
    }
}

fn meshes(meta: &MetaModel, state: usize) -> Vec<String> {
    let mut out = Vec::new();
    for &p in meta.states[state]
        .parts
        .iter()
        .flat_map(|&p| &meta.parts[p].properties)
    {
        if let PropValue::Resource(r) = meta.properties[p].value
            && meta.resources[r].type_id.0 == TYPE_MESH
        {
            let key = format!("mesh:{:08x}", meta.resources[r].guid()[3]);
            if !out.contains(&key) {
                out.push(key);
            }
        }
    }
    out
}

/// Makes the changes in a metamodel, in order. Returns what else changed.
pub fn change(meta: &mut MetaModel, edits: &[StateEdit], seed: &str) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    for edit in edits {
        match edit {
            StateEdit::Add { name, like, when } => {
                let when = parse(when)?;
                if when.is_empty() {
                    return Err(Error::InvalidArgument(format!(
                        "say when the new state `{name}` is shown: `health=1-50`, `distance=60-`"
                    )));
                }
                let like = ordinary(meta, like)?;
                let new = meta.add_state(&NewState {
                    name: name.clone(),
                    like,
                    when: Vec::new(),
                    seed: seed.to_owned(),
                })?;
                meta.states[new].conditions = meta.states[like].conditions.clone();
                for w in &when {
                    meta.set_range(new, w)?;
                }
                notes.extend(room(meta, new, &when)?);
            }
            StateEdit::Remove { state } => {
                let state = meta.state_index(state)?;
                notes.extend(meta.remove_state(state)?);
            }
            StateEdit::Rename { state, to } => {
                let state = meta.state_index(state)?;
                meta.rename_state(state, to)?;
            }
            StateEdit::When { state, when } => {
                let state = ordinary(meta, state)?;
                for w in parse(when)? {
                    meta.set_range(state, &w)?;
                }
            }
            StateEdit::Transition {
                name,
                like,
                from,
                to,
            } => {
                let all = |names: &[String]| {
                    (names.iter())
                        .map(|n| ordinary(meta, n))
                        .collect::<Result<Vec<_>>>()
                };
                let (from, to) = (all(from)?, all(to)?);
                let like = meta.state_index(like)?;
                meta.add_transition(name, &from, &to, like, &[], seed)?;
            }
        }
    }
    meta.compact();
    Ok(notes)
}

fn parse(when: &[String]) -> Result<Vec<When>> {
    when.iter().map(|w| When::parse(w)).collect()
}

fn ordinary(meta: &MetaModel, name: &str) -> Result<usize> {
    let state = meta.state_index(name)?;
    if meta.is_transition(state) {
        return Err(Error::InvalidArgument(format!(
            "`{name}` is a transition: it is shown between two states, not by a value"
        )));
    }
    Ok(state)
}

/// The states drawn in the place of a new one leave its range.
fn room(meta: &mut MetaModel, new: usize, when: &[When]) -> Result<Vec<String>> {
    let Some(w) = (when.iter())
        .find(|w| w.variable.eq_ignore_ascii_case("distance"))
        .or(when.first())
    else {
        return Ok(Vec::new());
    };
    let others: Vec<usize> = (0..meta.states.len())
        .filter(|&s| s != new && !meta.is_transition(s) && !meshes(meta, s).is_empty())
        .filter(|&s| meta.meet(new, s, &w.variable))
        .collect();
    meta.make_room(new, &others, &w.variable)
}

/// Makes the changes in the metamodel `resource` of `stream` as the workspace
/// has it, and in its copies in other streams that are the same: the game
/// takes the metamodel from whichever stream it loaded first. One undoable
/// operation; nothing is recorded with `dry_run`.
pub fn edit(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    stream: usize,
    resource: usize,
    edits: &[StateEdit],
    dry_run: bool,
) -> Result<StatesReport> {
    let file = game.open_stream(stream)?;
    let header = (file.layout().resources.get(resource))
        .map(|r| r.header)
        .filter(|h| h.type_id == TYPE_METAMODEL)
        .ok_or_else(|| {
            Error::InvalidArgument("not a metamodel: only a metamodel has states".into())
        })?;
    let name = game.streams()[stream].stream_name();
    let key = ResourceKey::new(&name, &header);
    let old = ws.current_data(game, stream, resource)?;
    let mut meta = MetaModel::parse(&old)?;
    let before = meta.state_problems();
    let was = meta.clone();
    let notes = change(&mut meta, edits, &format!("{key}"))?;
    let data = meta.encode()?;
    let mut warnings: Vec<String> = (meta.state_problems().into_iter())
        .filter(|p| !before.contains(p))
        .chain(meta.gap(&was))
        .collect();
    let one = |index: usize| ResourceEdit {
        index,
        data: data.clone(),
        storage: StorageChoice::Keep,
    };
    let mut changes = Vec::new();
    let mut changed = Vec::new();
    if data != old {
        changes.push((stream, vec![one(resource)]));
        changed.push(key.to_string());
        for e in &index.entries {
            let other = e.stream as usize;
            if e.header.type_id != header.type_id || e.header.ids != header.ids || other == stream {
                continue;
            }
            let copy = game.open_stream(other)?;
            let place = (copy.layout().resources.iter())
                .position(|r| r.header.type_id == header.type_id && r.header.ids == header.ids);
            let Some(place) = place else { continue };
            let name = game.streams()[other].stream_name();
            if ws.current_data(game, other, place)? == old {
                changes.push((other, vec![one(place)]));
                changed.push(ResourceKey::new(&name, &header).to_string());
            } else {
                warnings.push(format!(
                    "{name}: its copy of the metamodel is another one and keeps its states"
                ));
            }
        }
    }
    if !dry_run && !changes.is_empty() {
        let label = match edits {
            [StateEdit::Add { name, .. }] => format!("Add state {name}"),
            [StateEdit::Remove { state }] => format!("Remove state {state}"),
            [StateEdit::Rename { state, to }] => format!("Rename state {state} to {to}"),
            [StateEdit::When { state, .. }] => format!("Change when state {state} is shown"),
            [StateEdit::Transition { name, .. }] => format!("Add transition {name}"),
            _ => "Change states".to_owned(),
        };
        let label = format!("{label} of metamodel:{:08x}", header.ids[3]);
        ws.change_resources(game, &label, &changes, &[])?;
    }
    Ok(StatesReport {
        changed,
        notes,
        warnings,
        states: list(&meta),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::metamodel::tests::sample;

    fn names(meta: &MetaModel) -> Vec<String> {
        meta.states.iter().map(|s| s.name.clone()).collect()
    }

    #[test]
    fn states_are_added_moved_renamed_and_removed() {
        let mut meta = MetaModel::parse(&sample()).unwrap();
        meta.states[0].conditions.clear();
        meta.compact();
        let first = names(&meta);
        let add = StateEdit::Add {
            name: "S_hurt".into(),
            like: first[0].clone(),
            when: vec!["health=1-50".into()],
        };
        let steps = [
            add.clone(),
            StateEdit::Rename {
                state: "S_hurt".into(),
                to: "S_half".into(),
            },
            StateEdit::When {
                state: "S_half".into(),
                when: vec!["health=1-40".into()],
            },
            StateEdit::Transition {
                name: "T_half".into(),
                like: "S_half".into(),
                from: vec![first[0].clone()],
                to: vec!["S_half".into()],
            },
        ];
        let notes = change(&mut meta, &steps, "test").unwrap();
        assert!(!notes.is_empty());
        let states = list(&meta);
        let half = states.iter().find(|s| s.name == "S_half").unwrap();
        assert!(half.when.contains(&"health=1-40".to_owned()), "{half:?}");
        assert!(states.iter().any(|s| s.name == "T_half" && s.transition));
        assert_eq!(MetaModel::parse(&meta.encode().unwrap()).unwrap(), meta);
        // The transition goes with the state it leads to.
        change(
            &mut meta,
            &[StateEdit::Remove {
                state: "S_half".into(),
            }],
            "test",
        )
        .unwrap();
        assert!(!names(&meta).iter().any(|n| n == "S_half"));
        // A state no value shows is refused.
        let never = StateEdit::Add {
            name: "S_x".into(),
            like: first[0].clone(),
            when: Vec::new(),
        };
        assert!(change(&mut meta, &[never], "test").is_err());
        // As a program sends it.
        let text = serde_json::to_string(&add).unwrap();
        assert_eq!(serde_json::from_str::<StateEdit>(&text).unwrap(), add);
    }
}
