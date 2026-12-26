//! States of a `metamodel`: adding, removing and renaming them, their
//! conditions, and the transitions between them.
//!
//! # How the game runs them
//!
//! Read in `godfather2.exe` (PC 1.0.789.0), the instance of a metamodel is
//! built at `0x004A3DA0`, its states are worked out at `0x004A5BB0` and
//! `0x004A59E0` (`docs/formats/metamodel.md` §7):
//!
//! - **every** state whose conditions all hold is active, at the same time; a
//!   state without conditions always is. There is no first or initial state:
//!   the variables start at the game's defaults (`health` 100, everything
//!   else 0) and the states follow from them;
//! - a part several active states list is there once, and a part the new set
//!   of states lists as well is not switched off in between;
//! - states of the type `Transition` come second. The game first writes the
//!   active ordinary states into `stateEntering` (bit *n* is state *n*) and
//!   those that were active at any time before and are not now into
//!   `stateLeaving`, then looks at the transitions, whose conditions test
//!   those bits ([`OP_AND_OR_EQ`]). A mask of 0 there means "none";
//! - `distance` is measured from the camera to the edge of the model (0.9 of
//!   its bounding sphere) and only looked at when it goes into or out of the
//!   range of a state that has **both** ends (`0x004A6CF0`); the game keeps 8
//!   different ranges;
//! - a state of a type the game does not know is left out, and 64 states fit.
//!
//! Because the masks count states by their place, a new state goes to the
//! end, and [`MetaModel::remove_state`] renumbers them.

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;

use crate::hash::sdbm;
use crate::resource::mesh::TYPE_MESH;
use crate::resource::metamodel::{
    Condition, MetaModel, OP_AND_OR_EQ, OP_EQ, OP_GE, OP_GT, OP_LE, OP_LT, OP_NEQ, Part, PropValue,
    State, Variable,
};
use crate::resource::metamodel_write::MAX_STATES;
use crate::resource::neoguid::{self, MachineName};
use crate::resource::simgroup::{Guid, Hash32};
use crate::{Error, Result};

/// The state type of a transition.
pub const TRANSITION: &str = "Transition";
/// The variable the camera distance is in.
pub const DISTANCE: &str = "distance";
/// The variable the health of a `Destructible` is in, in percent.
pub const HEALTH: &str = "health";
const ENTERING: &str = "stateEntering";
const LEAVING: &str = "stateLeaving";
/// The far end the game gives a level that has none after it.
pub const FAR: f64 = 10_000.0;
/// Different distance ranges the game keeps per metamodel (`0x004A6CF0`).
pub const MAX_RANGES: usize = 8;

/// State types in the game files; the game knows a few more, but none by name.
pub const STATE_TYPES: [&str; 11] = [
    "State",
    "LodState",
    "DestructibleState",
    TRANSITION,
    "BuildingDestructibleState",
    "KnobState",
    "SignalState",
    "PowerState",
    "VehicleDamageState",
    "VehicleTaillightState",
    "VehicleHeadlightState",
];

/// Variables of the game files with their kind (1 bool, 2 int, 4 float).
const VARIABLES: [(&str, u32); 14] = [
    (HEALTH, 2),
    (DISTANCE, 4),
    (ENTERING, 2),
    (LEAVING, 2),
    ("bldgState", 2),
    ("KnobState", 2),
    ("SignalState", 2),
    ("MM::SetPower", 1),
    ("forIGCs", 1),
    ("isDriving", 1),
    ("isHeadLightDamaged", 1),
    ("isPlayerOccupied", 1),
    ("isTailLightDamaged", 1),
    ("isTaillightOn", 1),
];

fn bad(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// When a state is shown: the values of one variable, both ends included.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct When {
    pub variable: String,
    pub from: f64,
    pub to: f64,
}

impl When {
    pub fn new(variable: &str, from: f64, to: f64) -> Self {
        Self {
            variable: variable.to_owned(),
            from,
            to,
        }
    }

    fn is(&self, variable: &str) -> bool {
        self.variable.eq_ignore_ascii_case(variable)
    }

    /// Reads `health=1-50`, `distance=40-` (to the far end), `bldgState=2`.
    pub fn parse(text: &str) -> Result<Self> {
        let wrong = || {
            bad(format!(
                "`{text}`: write the variable and its values, `health=1-50`, `distance=40-300` or \
                 `bldgState=2`"
            ))
        };
        let (variable, values) = text.split_once('=').ok_or_else(wrong)?;
        let variable = variable.trim();
        if variable.is_empty() {
            return Err(wrong());
        }
        let (from, to) = Self::parse_range(values).ok_or_else(wrong)?;
        Ok(Self::new(variable, from, to))
    }

    /// `1-50`, `40-` (an open end is infinite) or one value.
    pub fn parse_range(text: &str) -> Option<(f64, f64)> {
        let number = |t: &str| t.trim().parse::<f64>().ok().filter(|v| v.is_finite());
        let (from, to) = match text.trim().split_once('-') {
            None => {
                let v = number(text)?;
                (v, v)
            }
            Some((a, "")) => (number(a)?, f64::INFINITY),
            Some((a, b)) => (number(a)?, number(b)?),
        };
        (from >= 0.0 && from <= to).then_some((from, to))
    }
}

impl std::fmt::Display for When {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.from == self.to {
            write!(f, "{} = {}", self.variable, self.from)
        } else {
            write!(f, "{} {}..{}", self.variable, self.from, self.to)
        }
    }
}

/// A state to add with [`MetaModel::add_state`].
#[derive(Debug, Clone)]
pub struct NewState {
    pub name: String,
    /// The state whose parts, properties and type it takes.
    pub like: usize,
    pub when: Vec<When>,
    /// What the new GUIDs are made from.
    pub seed: String,
}

/// What a change did to the other states, for a plan.
pub type Notes = Vec<String>;

impl MetaModel {
    /// The state with this name (any case).
    pub fn state_index(&self, name: &str) -> Result<usize> {
        let name = name.trim();
        self.states
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| {
                let names: Vec<&str> = self.states.iter().map(|s| s.name.as_str()).collect();
                bad(format!(
                    "the metamodel has no state `{name}`; it has {}",
                    if names.is_empty() {
                        "none".to_owned()
                    } else {
                        names.join(", ")
                    }
                ))
            })
    }

    pub fn is_transition(&self, state: usize) -> bool {
        self.states[state]
            .type_name
            .eq_ignore_ascii_case(TRANSITION)
    }

    fn kind(&self, variable: usize) -> u32 {
        self.variables.get(variable).map_or(0, |v| v.kind)
    }

    fn number(&self, c: &Condition) -> f64 {
        match self.kind(c.variable) {
            4 => f64::from(f32::from_bits(c.value)),
            _ => f64::from(c.value),
        }
    }

    /// The values of `variable` a state is shown at: `None` when it does not
    /// ask about it. Conditions other than bounds and equality are not a
    /// range and give `None` too.
    pub fn range(&self, state: usize, variable: &str) -> Option<(f64, f64)> {
        let mut out: Option<(f64, f64)> = None;
        for &c in &self.states[state].conditions {
            let c = &self.conditions[c];
            if !self.variables[c.variable]
                .name
                .eq_ignore_ascii_case(variable)
            {
                continue;
            }
            let v = self.number(c);
            let step = if self.kind(c.variable) == 4 { 0.0 } else { 1.0 };
            let (lo, hi) = out.get_or_insert((0.0, f64::INFINITY));
            match c.operator {
                OP_GE => *lo = lo.max(v),
                OP_GT => *lo = lo.max(v + step),
                OP_LE => *hi = hi.min(v),
                OP_LT => *hi = hi.min(v - step),
                OP_EQ => (*lo, *hi) = (v, v),
                _ => return None,
            }
        }
        out
    }

    /// The conditions of a state as ranges, a variable each; what is not a
    /// range (`≠`, the masks of a transition) is left out.
    pub fn when(&self, state: usize) -> Vec<When> {
        let mut out: Vec<When> = Vec::new();
        for &c in &self.states[state].conditions {
            let name = &self.variables[self.conditions[c].variable].name;
            if !out.iter().any(|w| w.is(name))
                && let Some((from, to)) = self.range(state, name)
            {
                out.push(When::new(name, from, to));
            }
        }
        out
    }

    fn variable(&mut self, name: &str) -> Result<usize> {
        if let Some(i) = (self.variables.iter()).position(|v| v.name.eq_ignore_ascii_case(name)) {
            return Ok(i);
        }
        let Some((name, kind)) = (VARIABLES.iter()).find(|v| v.0.eq_ignore_ascii_case(name)) else {
            return Err(bad(format!(
                "the game has no metamodel variable `{name}`; it has {}",
                VARIABLES
                    .iter()
                    .map(|v| v.0)
                    .filter(|v| ![ENTERING, LEAVING].contains(v))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        };
        self.variables.push(Variable {
            name: (*name).to_owned(),
            hash: Hash32(sdbm(name.to_ascii_lowercase().as_bytes())),
            kind: *kind,
        });
        Ok(self.variables.len() - 1)
    }

    /// The entry of the condition table, an existing one when there is one.
    fn condition(&mut self, value: u32, variable: usize, operator: u32) -> usize {
        let wanted = Condition {
            value,
            variable,
            operator,
        };
        match self.conditions.iter().position(|c| *c == wanted) {
            Some(i) => i,
            None => {
                self.conditions.push(wanted);
                self.conditions.len() - 1
            }
        }
    }

    fn conditions_for(&mut self, when: &When) -> Result<Vec<usize>> {
        let v = self.variable(&when.variable)?;
        let kind = self.kind(v);
        let name = self.variables[v].name.clone();
        let far = if name.eq_ignore_ascii_case(DISTANCE) {
            FAR
        } else {
            100.0
        };
        let (from, to) = (when.from, if when.to.is_finite() { when.to } else { far });
        if from > to {
            return Err(bad(format!("{name}: {from} is more than {to}")));
        }
        let bits = |x: f64| -> Result<u32> {
            if kind == 4 {
                return Ok((x as f32).to_bits());
            }
            if x.fract() != 0.0 || x < 0.0 || x > f64::from(i32::MAX) {
                return Err(bad(format!("{name} takes whole numbers, not {x}")));
            }
            if kind == 1 && x > 1.0 {
                return Err(bad(format!("{name} is 0 or 1, not {x}")));
            }
            Ok(x as u32)
        };
        let (lo, hi) = (bits(from)?, bits(to)?);
        let bounded = [HEALTH, DISTANCE]
            .iter()
            .any(|b| name.eq_ignore_ascii_case(b));
        if from == to && !bounded {
            return Ok(vec![self.condition(lo, v, OP_EQ)]);
        }
        if kind == 1 {
            return Err(bad(format!("{name} is one value, 0 or 1, not a range")));
        }
        Ok(vec![
            self.condition(lo, v, OP_GE),
            self.condition(hi, v, OP_LE),
        ])
    }

    /// Sets the values of one variable a state is shown at; its other
    /// conditions stay.
    pub fn set_range(&mut self, state: usize, when: &When) -> Result<()> {
        let new = self.conditions_for(when)?;
        let old = std::mem::take(&mut self.states[state].conditions);
        let is = |m: &Self, c: usize| when.is(&m.variables[m.conditions[c].variable].name);
        let at = (old.iter().position(|&c| is(self, c))).unwrap_or(old.len());
        let mut list: Vec<usize> = old.iter().copied().filter(|&c| !is(self, c)).collect();
        for (k, c) in new.into_iter().enumerate() {
            list.insert((at + k).min(list.len()), c);
        }
        self.states[state].conditions = list;
        Ok(())
    }

    /// Replaces every condition of an ordinary state.
    pub fn set_when(&mut self, state: usize, when: &[When]) -> Result<()> {
        if self.is_transition(state) {
            return Err(bad(format!(
                "`{}` is a transition: it is shown by the states before and after it",
                self.states[state].name
            )));
        }
        let mut list = Vec::new();
        for w in when {
            list.extend(self.conditions_for(w)?);
        }
        self.states[state].conditions = list;
        Ok(())
    }

    fn guid_taken(&self, guid: &Guid) -> bool {
        (self.states.iter().map(|s| &s.guid))
            .chain((self.parts.iter().chain(&self.sub_objects)).map(|p| &p.guid))
            .any(|g| g == guid)
    }

    fn new_guid(&self, seed: &str) -> Guid {
        neoguid::new_guid(&MachineName::TOOLKIT, seed, |g| self.guid_taken(g))
    }

    fn check_name(&self, name: &str) -> Result<()> {
        if name.trim().is_empty() || name.contains('\0') {
            return Err(bad("a state needs a name"));
        }
        if name.contains(['@', '#', '+', ':', '=', ',']) {
            return Err(bad(format!(
                "`{name}`: a state name cannot have any of @ # + : = , (they have a meaning in \
                 the names of the objects of a model file)"
            )));
        }
        if self
            .states
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(name))
        {
            return Err(bad(format!(
                "the metamodel already has a state `{name}`: take another name"
            )));
        }
        Ok(())
    }

    /// Adds a state after the others and returns its number. It lists the
    /// parts of the state it is like (the same ones: the game does not
    /// switch a shared part off and on), the other states stay as they are.
    pub fn add_state(&mut self, new: &NewState) -> Result<usize> {
        self.check_name(&new.name)?;
        if self.states.len() >= MAX_STATES {
            return Err(bad(format!(
                "the metamodel has {MAX_STATES} states, the game takes no more"
            )));
        }
        let like = (self.states.get(new.like).cloned())
            .ok_or_else(|| bad(format!("no state {}", new.like)))?;
        let mut conditions = Vec::new();
        for w in &new.when {
            conditions.extend(self.conditions_for(w)?);
        }
        let guid = self.new_guid(&format!("{}:state:{}", new.seed, new.name));
        self.states.push(State {
            name: new.name.clone(),
            guid,
            conditions,
            ..like
        });
        Ok(self.states.len() - 1)
    }

    /// Gives a state a part of its own instead of a shared one, so that the
    /// other states keep theirs; the property that holds resource `old` gets
    /// `new`. Returns whether the state had such a part.
    pub fn swap_resource(&mut self, state: usize, old: usize, new: usize, seed: &str) -> bool {
        let mut found = false;
        for place in 0..self.states[state].parts.len() {
            let part = self.states[state].parts[place];
            let refers = |m: &Self, p: usize| m.properties[p].value == PropValue::Resource(old);
            if !self.parts[part].properties.iter().any(|&p| refers(self, p)) {
                continue;
            }
            found = true;
            let mut own: Part = self.parts[part].clone();
            own.guid = self.new_guid(&format!("{seed}:part:{place}:{new}"));
            for p in &mut own.properties {
                if refers(self, *p) {
                    let mut property = self.properties[*p].clone();
                    property.value = PropValue::Resource(new);
                    *p = match self.properties.iter().position(|q| *q == property) {
                        Some(i) => i,
                        None => {
                            self.properties.push(property);
                            self.properties.len() - 1
                        }
                    };
                }
            }
            self.parts.push(own);
            self.states[state].parts[place] = self.parts.len() - 1;
        }
        found
    }

    /// Takes the values of `variable` the new state has from the states
    /// `others`, so that they are not drawn together. A state left with
    /// values on both sides is split in two. An error when nothing is left of
    /// one of them.
    pub fn make_room(&mut self, new: usize, others: &[usize], variable: &str) -> Result<Notes> {
        let Some((lo, hi)) = self.range(new, variable) else {
            return Ok(Notes::new());
        };
        let v = self.variable(variable)?;
        let whole = self.kind(v) != 4;
        let end = if variable.eq_ignore_ascii_case(DISTANCE) {
            FAR
        } else {
            100.0
        };
        let hi = hi.min(end.max(lo));
        let step = if whole { 1.0 } else { 0.0 };
        let mut notes = Notes::new();
        for &state in others {
            let (a, b) = self.range(state, variable).unwrap_or((0.0, end));
            let b = b.min(end.max(a));
            if hi < a || lo > b || (!whole && (hi == a || lo == b)) {
                continue;
            }
            let below = (lo - step >= a && lo > a).then_some((a, lo - step));
            let above = (hi + step <= b && hi < b).then_some((hi + step, b));
            let name = self.states[state].name.clone();
            let set = |m: &mut Self, s: usize, r: (f64, f64)| {
                m.set_range(s, &When::new(variable, r.0, r.1))
            };
            let (main, second) = match (below, above) {
                (None, None) => {
                    return Err(bad(format!(
                        "`{}` at {variable} {lo}..{hi} would leave nothing of the state \
                         `{name}` ({variable} {a}..{b}): give the new state other values, or \
                         import the object over `{name}`",
                        self.states[new].name
                    )));
                }
                // The object before any damage and the nearest level keep
                // the name.
                (Some(b), Some(a)) if whole => (a, Some(b)),
                (Some(b), Some(a)) => (b, Some(a)),
                (Some(r), None) | (None, Some(r)) => (r, None),
            };
            set(self, state, main)?;
            notes.push(format!("`{name}`: {variable} {}..{}", main.0, main.1));
            if let Some(second) = second {
                let copy = (2..)
                    .map(|n| format!("{name}_{n}"))
                    .find(|n| self.check_name(n).is_ok())
                    .expect("a free name");
                let when: Vec<When> = self.when(state);
                let seed = format!("{:?}:{name}", self.states[new].guid);
                let i = self.add_state(&NewState {
                    name: copy.clone(),
                    like: state,
                    when: Vec::new(),
                    seed,
                })?;
                self.states[i].conditions = self.states[state].conditions.clone();
                debug_assert_eq!(when, self.when(i));
                set(self, i, second)?;
                self.follow(state, i);
                notes.push(format!("`{copy}`: {variable} {}..{}", second.0, second.1));
            }
        }
        Ok(notes)
    }

    fn is_mask(&self, c: &Condition) -> bool {
        c.operator == OP_AND_OR_EQ
            && [ENTERING, LEAVING]
                .iter()
                .any(|v| self.variables[c.variable].name.eq_ignore_ascii_case(v))
    }

    /// Lets state `new` take part in every transition state `old` takes part
    /// in: a further level of detail of the same object.
    pub fn follow(&mut self, old: usize, new: usize) {
        for i in 0..self.conditions.len() {
            if self.is_mask(&self.conditions[i])
                && old < 32
                && new < 32
                && self.conditions[i].value >> old & 1 == 1
            {
                self.conditions[i].value |= 1 << new;
            }
        }
    }

    /// Transitions "to nothing" (the object is gone and leaves an effect) end
    /// in state `new`, which is shown where nothing was before.
    pub fn end_transitions_in(&mut self, new: usize) -> Notes {
        let mut notes = Notes::new();
        if new >= 32 {
            return notes;
        }
        for i in 0..self.states.len() {
            if !self.is_transition(i) {
                continue;
            }
            for k in 0..self.states[i].conditions.len() {
                let c = self.conditions[self.states[i].conditions[k]].clone();
                if self.is_mask(&c)
                    && c.value == 0
                    && self.variables[c.variable]
                        .name
                        .eq_ignore_ascii_case(ENTERING)
                {
                    let own = self.condition(1 << new, c.variable, OP_AND_OR_EQ);
                    self.states[i].conditions[k] = own;
                    notes.push(format!(
                        "the transition `{}` now ends in `{}`",
                        self.states[i].name, self.states[new].name
                    ));
                }
            }
        }
        notes
    }

    /// Whether some ordinary state can be active at this value of `variable`.
    pub fn shown_at(&self, variable: &str, value: f64) -> bool {
        (0..self.states.len())
            .filter(|&s| !self.is_transition(s))
            .any(|s| self.accepts(s, variable, value))
    }

    /// Whether a state has a mesh to draw, not only on the minimap.
    fn draws(&self, state: usize) -> bool {
        let parts = self.states[state].parts.iter().map(|&p| &self.parts[p]);
        (parts.filter(|p| p.type_name != "MinimapPart"))
            .flat_map(|p| &p.properties)
            .any(|&p| match self.properties[p].value {
                PropValue::Resource(r) => self.resources[r].type_id.0 == TYPE_MESH,
                _ => false,
            })
    }

    /// Where the model was drawn in `before` and is not any more, by its
    /// health and the distance: a hole a change of states left.
    pub fn gap(&self, before: &Self) -> Option<String> {
        let drawn = |m: &Self, health: f64, distance: f64| {
            (0..m.states.len())
                .filter(|&s| !m.is_transition(s) && m.draws(s))
                .any(|s| m.accepts(s, HEALTH, health) && m.accepts(s, DISTANCE, distance))
        };
        let mut ends = vec![0.0, FAR];
        for m in [self, before] {
            for (a, b) in (0..m.states.len()).filter_map(|s| m.range(s, DISTANCE)) {
                ends.extend([a.min(FAR), b.min(FAR)]);
            }
        }
        ends.sort_by(f64::total_cmp);
        ends.dedup();
        for w in ends.windows(2) {
            let middle = f64::midpoint(w[0], w[1]);
            let hole = |h: &u32| {
                let h = f64::from(*h);
                drawn(before, h, middle) && !drawn(self, h, middle)
            };
            if let Some(first) = (0..=100).find(hole) {
                let last = (first..=100).take_while(hole).last().unwrap_or(first);
                return Some(format!(
                    "nothing is drawn at {first} to {last} % of health from {} to {} m from the \
                     camera, where the model was drawn before",
                    w[0], w[1]
                ));
            }
        }
        None
    }

    /// Whether the conditions of a state on `variable` hold at this value.
    pub fn accepts(&self, state: usize, variable: &str, value: f64) -> bool {
        self.states[state].conditions.iter().all(|&c| {
            let c = &self.conditions[c];
            if !self.variables[c.variable]
                .name
                .eq_ignore_ascii_case(variable)
            {
                return true;
            }
            let v = self.number(c);
            match c.operator {
                OP_GE => value >= v,
                OP_GT => value > v,
                OP_LE => value <= v,
                OP_LT => value < v,
                OP_EQ => value == v,
                OP_NEQ => value != v,
                _ => true,
            }
        })
    }

    /// Whether two states can be active at once, by everything but the
    /// variable `except`.
    pub fn meet(&self, a: usize, b: usize, except: &str) -> bool {
        let one = |a: usize, b: usize| {
            self.when(a).iter().all(|w| {
                if w.is(except) {
                    return true;
                }
                if w.from == w.to {
                    return self.accepts(b, &w.variable, w.from);
                }
                // Levels that end where the next begins do not meet.
                let real = (self.variables.iter()).any(|v| v.kind == 4 && w.is(&v.name));
                (self.range(b, &w.variable)).is_none_or(|(lo, hi)| {
                    if lo == hi {
                        self.accepts(a, &w.variable, lo)
                    } else if real {
                        w.from < hi && lo < w.to
                    } else {
                        w.from <= hi && lo <= w.to
                    }
                })
            })
        };
        one(a, b) && one(b, a)
    }

    /// Adds a transition: the parts of state `like` with the numbers `parts`
    /// (all of them without any) appear when the object goes from one of the
    /// states `leaving` to one of `entering` (none: to no state at all).
    pub fn add_transition(
        &mut self,
        name: &str,
        leaving: &[usize],
        entering: &[usize],
        like: usize,
        parts: &[usize],
        seed: &str,
    ) -> Result<usize> {
        let mask = |m: &Self, list: &[usize]| -> Result<u32> {
            list.iter().try_fold(0, |mask, &s| {
                if s >= m.states.len() || m.is_transition(s) {
                    return Err(bad(format!("{s} is not an ordinary state")));
                }
                if s >= 32 {
                    return Err(bad("a transition can tell the first 32 states only"));
                }
                Ok(mask | 1 << s)
            })
        };
        if leaving.is_empty() {
            return Err(bad("a transition needs a state it comes from"));
        }
        let (from, to) = (mask(self, leaving)?, mask(self, entering)?);
        let i = self.add_state(&NewState {
            name: name.to_owned(),
            like,
            when: Vec::new(),
            seed: seed.to_owned(),
        })?;
        let (l, e) = (self.variable(LEAVING)?, self.variable(ENTERING)?);
        let conditions = vec![
            self.condition(from, l, OP_AND_OR_EQ),
            self.condition(to, e, OP_AND_OR_EQ),
        ];
        let state = &mut self.states[i];
        state.type_name = TRANSITION.to_owned();
        state.type_hash = sdbm(TRANSITION.to_ascii_lowercase().as_bytes());
        state.conditions = conditions;
        state.properties.clear();
        if !parts.is_empty() {
            let all = std::mem::take(&mut state.parts);
            for &p in parts {
                let part = (all.get(p)).ok_or_else(|| {
                    bad(format!("the state has {} part(s), no part {p}", all.len()))
                })?;
                state.parts.push(*part);
            }
        }
        Ok(i)
    }

    /// Renames a state. Nothing in the game goes by the name.
    pub fn rename_state(&mut self, state: usize, name: &str) -> Result<()> {
        if self.states[state].name != name {
            let old = std::mem::take(&mut self.states[state].name);
            if let Err(e) = self.check_name(name) {
                self.states[state].name = old;
                return Err(e);
            }
            self.states[state].name = name.to_owned();
        }
        Ok(())
    }

    /// Removes a state and what only it used. The masks of the transitions
    /// are renumbered; a transition with nothing left to come from or go to
    /// goes too, and a neighbour in health or distance takes over the values
    /// (the healthier, the nearer one).
    pub fn remove_state(&mut self, state: usize) -> Result<Notes> {
        if state >= self.states.len() {
            return Err(bad(format!("no state {state}")));
        }
        let mut notes = Notes::new();
        let ordinary = !self.is_transition(state);
        if ordinary && (0..self.states.len()).all(|s| s == state || self.is_transition(s)) {
            return Err(bad(format!(
                "`{}` is the only state: without it the object shows nothing",
                self.states[state].name
            )));
        }
        if ordinary {
            for variable in [HEALTH, DISTANCE] {
                if let Some(note) = self.give_away(state, variable)? {
                    notes.push(note);
                    break;
                }
            }
        }
        // Transitions that lose their last state.
        let empties = |m: &Self, s: usize| {
            m.states[s].conditions.iter().any(|&c| {
                let c = &m.conditions[c];
                m.is_mask(c) && state < 32 && c.value == 1 << state
            })
        };
        let mut gone = vec![state];
        for s in 0..self.states.len() {
            if s != state && ordinary && self.is_transition(s) && empties(self, s) {
                notes.push(format!(
                    "the transition `{}` goes with it",
                    self.states[s].name
                ));
                gone.push(s);
            }
        }
        gone.sort_unstable();
        for &s in gone.iter().rev() {
            self.states.remove(s);
            for i in 0..self.conditions.len() {
                if self.is_mask(&self.conditions[i]) {
                    let mask = self.conditions[i].value;
                    let low = mask & ((1u64 << s.min(32)) - 1) as u32;
                    let high = if s < 31 { mask >> (s + 1) << s } else { 0 };
                    self.conditions[i].value = low | high;
                }
            }
        }
        self.compact();
        Ok(notes)
    }

    /// Lets the neighbour of a state that is about to go have its values.
    fn give_away(&mut self, state: usize, variable: &str) -> Result<Option<String>> {
        let Some((lo, hi)) = self.range(state, variable) else {
            return Ok(None);
        };
        let v = self.variable(variable)?;
        let whole = self.kind(v) != 4;
        let step = if whole { 1.0 } else { 0.0 };
        let others = |m: &Self, s: usize| -> Vec<When> {
            m.when(s).into_iter().filter(|w| !w.is(variable)).collect()
        };
        let mine = others(self, state);
        let mut up = None;
        let mut down = None;
        for s in 0..self.states.len() {
            if s == state || self.is_transition(s) || others(self, s) != mine {
                continue;
            }
            let Some((a, b)) = self.range(s, variable) else {
                continue;
            };
            if a == hi + step || a == hi {
                up = up.or(Some((s, (lo, b))));
            }
            if b + step == lo || b == lo {
                down = down.or(Some((s, (a, hi))));
            }
        }
        let next = if whole { up.or(down) } else { down.or(up) };
        let Some((s, (from, to))) = next else {
            return Ok(None);
        };
        self.set_range(s, &When::new(variable, from, to))?;
        Ok(Some(format!(
            "`{}` takes over: {variable} {from}..{to}",
            self.states[s].name
        )))
    }

    /// Drops entries nothing refers to; the game files have none. Equal
    /// conditions become one entry, as the exporter has them.
    pub fn compact(&mut self) {
        // Equal conditions first.
        let mut first: Vec<usize> = Vec::with_capacity(self.conditions.len());
        for (i, c) in self.conditions.iter().enumerate() {
            first.push((self.conditions[..i].iter().position(|d| d == c)).unwrap_or(i));
        }
        for s in &mut self.states {
            for c in &mut s.conditions {
                *c = first[*c];
            }
        }
        let used = |lists: &mut dyn Iterator<Item = usize>, n: usize| -> Vec<Option<usize>> {
            let set: HashSet<usize> = lists.collect();
            let mut next = 0;
            (0..n)
                .map(|i| {
                    set.contains(&i).then(|| {
                        next += 1;
                        next - 1
                    })
                })
                .collect()
        };
        fn keep<T>(table: &mut Vec<T>, map: &[Option<usize>]) {
            let mut i = 0;
            table.retain(|_| {
                i += 1;
                map[i - 1].is_some()
            });
        }
        let move_all = |list: &mut Vec<usize>, map: &[Option<usize>]| {
            for i in list {
                *i = map[*i].expect("in use");
            }
        };
        let parts = used(
            &mut self.states.iter().flat_map(|s| s.parts.iter().copied()),
            self.parts.len(),
        );
        keep(&mut self.parts, &parts);
        for s in &mut self.states {
            move_all(&mut s.parts, &parts);
        }
        // Sub-objects may refer to one another through their properties.
        let mut objects: HashSet<usize> = HashSet::new();
        let mut open: Vec<usize> = (self.parts.iter().flat_map(|p| &p.properties))
            .chain(self.states.iter().flat_map(|s| &s.properties))
            .copied()
            .collect();
        while let Some(p) = open.pop() {
            if let PropValue::Object(o) = self.properties[p].value
                && objects.insert(o)
            {
                open.extend(&self.sub_objects[o].properties);
            }
        }
        let objects = used(&mut objects.into_iter(), self.sub_objects.len());
        keep(&mut self.sub_objects, &objects);
        let properties = used(
            &mut (self.states.iter().flat_map(|s| &s.properties))
                .chain((self.parts.iter().chain(&self.sub_objects)).flat_map(|p| &p.properties))
                .copied(),
            self.properties.len(),
        );
        keep(&mut self.properties, &properties);
        for s in &mut self.states {
            move_all(&mut s.properties, &properties);
        }
        for p in self.parts.iter_mut().chain(&mut self.sub_objects) {
            move_all(&mut p.properties, &properties);
        }
        let resources = used(
            &mut self.properties.iter().filter_map(|p| match p.value {
                PropValue::Resource(r) => Some(r),
                _ => None,
            }),
            self.resources.len(),
        );
        keep(&mut self.resources, &resources);
        for p in &mut self.properties {
            match &mut p.value {
                PropValue::Resource(r) => *r = resources[*r].expect("in use"),
                PropValue::Object(o) => *o = objects[*o].expect("in use"),
                _ => {}
            }
        }
        let conditions = used(
            &mut self
                .states
                .iter()
                .flat_map(|s| s.conditions.iter().copied()),
            self.conditions.len(),
        );
        keep(&mut self.conditions, &conditions);
        for s in &mut self.states {
            move_all(&mut s.conditions, &conditions);
        }
        let variables = used(
            &mut self.conditions.iter().map(|c| c.variable),
            self.variables.len(),
        );
        keep(&mut self.variables, &variables);
        for c in &mut self.conditions {
            c.variable = variables[c.variable].expect("in use");
        }
    }

    /// What will not work in the game, for a plan and for `validate`.
    pub fn state_problems(&self) -> Notes {
        let mut out = Notes::new();
        let mut ranges: BTreeMap<(u64, u64), ()> = BTreeMap::new();
        for (i, s) in self.states.iter().enumerate() {
            let mut ends = [false; 2];
            for &c in &s.conditions {
                let c = &self.conditions[c];
                if self.variables[c.variable]
                    .name
                    .eq_ignore_ascii_case(DISTANCE)
                {
                    ends[0] |= c.operator == OP_GE;
                    ends[1] |= c.operator == OP_LE;
                }
            }
            if ends[0] != ends[1] {
                out.push(format!(
                    "`{}` has one end of its distance range only: the game looks at the distance \
                     of ranges with both ends",
                    s.name
                ));
            }
            if let (true, Some((lo, hi))) = (ends[0] && ends[1], self.range(i, DISTANCE)) {
                ranges.insert((lo.to_bits(), hi.to_bits()), ());
            }
            if !STATE_TYPES
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&s.type_name))
            {
                out.push(format!(
                    "`{}` is of the type `{}`, which no metamodel of the game has",
                    s.name, s.type_name
                ));
            }
        }
        if ranges.len() > MAX_RANGES {
            out.push(format!(
                "{} different distance ranges: the game looks at the first {MAX_RANGES}",
                ranges.len()
            ));
        }
        out
    }
}

/// The word for an operator, for a listing.
pub fn operator_name(operator: u32) -> &'static str {
    match operator {
        OP_GT => ">",
        OP_LT => "<",
        OP_GE => "≥",
        OP_LE => "≤",
        OP_EQ => "=",
        OP_NEQ => "≠",
        _ => "&",
    }
}

#[cfg(test)]
mod tests;
