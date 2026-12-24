//! A conversation without the game: the tree walked node by node, with the
//! answers and the variables given by hand.
//!
//! Only what the tree itself does is played: flags of the NPC set by a node
//! are read back by later conditions (`0x0C + flag`), every other question
//! has the answer it is given, false at first. What the game does with an
//! assignment (messages to the logic, the camera) is listed, not done.

use std::collections::BTreeMap;

use serde::Serialize;

use super::variables;
use crate::resource::dlg::{
    self, CHOICE_SLOTS, Dialogue, KIND_CHOICE, KIND_END, KIND_LINE, OPTION_TIMEOUT, PLAYER_OPTIONS,
};
use crate::{Error, Result};

/// Nodes passed without a line or a choice before the walk is given up.
const STEPS: usize = 10_000;

/// One thing that happened.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum Step {
    /// A line is said.
    Line { node: usize, speaker: u32 },
    /// A choice is offered.
    Offer { node: usize },
    /// The player's answer; option 3 is "the time is over".
    Answer { node: usize, option: usize },
    /// A condition was tested.
    Test { node: usize, met: bool },
    /// A variable or a flag was set.
    Set {
        node: usize,
        variable: u32,
        value: u32,
    },
    /// Any other node.
    Other { node: usize },
    /// The conversation ended at the end node or on an empty branch.
    End { node: Option<usize> },
}

/// Where the conversation stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum State {
    /// A line was said; [`Run::next`] goes on.
    Line {
        node: usize,
    },
    /// An answer is needed: [`Run::choose`].
    Choice {
        node: usize,
    },
    Ended,
    /// The nodes lead in a circle with no line, choice or end.
    Endless {
        node: usize,
    },
}

/// A conversation being played.
#[derive(Debug, Clone)]
pub struct Run {
    /// Values of the variables; one that is missing reads as 0.
    pub variables: BTreeMap<u32, u32>,
    pub state: State,
    pub log: Vec<Step>,
}

impl Run {
    /// Starts the conversation and goes to the first line or choice.
    pub fn start(d: &Dialogue, variables: BTreeMap<u32, u32>) -> Self {
        let mut run = Self {
            variables,
            state: State::Ended,
            log: Vec::new(),
        };
        run.go(d, (!d.nodes.is_empty()).then_some(0));
        run
    }

    /// Goes on after a line.
    pub fn next(&mut self, d: &Dialogue) {
        if let State::Line { node } = self.state {
            let to = d.nodes.get(node).and_then(|n| n.children.first().copied());
            self.go(d, to.flatten());
        }
    }

    /// Answers the choice with one of its options, or lets the time run out
    /// with [`OPTION_TIMEOUT`].
    pub fn choose(&mut self, d: &Dialogue, option: usize) -> Result<()> {
        let State::Choice { node } = self.state else {
            return Err(Error::InvalidArgument("no choice is open".into()));
        };
        if !options(d, node).contains(&option) {
            return Err(Error::InvalidArgument(format!(
                "choice node {node} has no option {option}"
            )));
        }
        self.log.push(Step::Answer { node, option });
        self.go(d, d.nodes[node].children.get(option).copied().flatten());
        Ok(())
    }

    fn go(&mut self, d: &Dialogue, to: Option<usize>) {
        let mut at = to;
        for _ in 0..STEPS {
            let Some((node, n)) = at.and_then(|i| Some((i, d.nodes.get(i)?))) else {
                self.log.push(Step::End { node: None });
                self.state = State::Ended;
                return;
            };
            let first = n.children.first().copied().flatten();
            match n.kind {
                KIND_LINE => {
                    let speaker = n.word(dlg::LINE_SPEAKER).unwrap_or(0);
                    self.log.push(Step::Line { node, speaker });
                    self.state = State::Line { node };
                    return;
                }
                KIND_CHOICE => {
                    self.log.push(Step::Offer { node });
                    self.state = State::Choice { node };
                    return;
                }
                KIND_END => {
                    self.log.push(Step::End { node: Some(node) });
                    self.state = State::Ended;
                    return;
                }
                _ => {}
            }
            if let Some(t) = variables::tested(d, node) {
                let met = self.test(n.kind, &t);
                self.log.push(Step::Test { node, met });
                at = n.children.get(met as usize).copied().flatten();
            } else if let Some((variable, value)) = variables::written(d, node) {
                self.variables.insert(variable, value);
                self.log.push(Step::Set {
                    node,
                    variable,
                    value,
                });
                at = first;
            } else {
                self.log.push(Step::Other { node });
                at = first;
            }
        }
        self.state = State::Endless {
            node: at.unwrap_or(0),
        };
    }

    fn test(&self, kind: u32, t: &dlg::Test) -> bool {
        let value = self.variables.get(&t.variable).copied().unwrap_or(0);
        let (a, b) = match t.value_type {
            0 => (
                (value & 0xFF != 0) as i32 as f64,
                (t.raw_value & 0xFF != 0) as i32 as f64,
            ),
            1 => (value as i32 as f64, t.raw_value as i32 as f64),
            _ => (
                f32::from_bits(value) as f64,
                f32::from_bits(t.raw_value) as f64,
            ),
        };
        match kind {
            3 => a != b,
            4 => a < b,
            5 => a > b,
            _ => a == b,
        }
    }
}

/// The options of a choice that can be taken: those the player sees (with a
/// label) and the end of the time when the choice has a branch for it.
pub fn options(d: &Dialogue, node: usize) -> Vec<usize> {
    let Some(n) = d.nodes.get(node).filter(|n| n.kind == KIND_CHOICE) else {
        return Vec::new();
    };
    let mut out: Vec<usize> = PLAYER_OPTIONS
        .into_iter()
        .filter(|&o| d.option_label(node, o).is_some())
        .collect();
    if n.children.len() == CHOICE_SLOTS && n.children[OPTION_TIMEOUT].is_some() && timed(d, node) {
        out.push(OPTION_TIMEOUT);
    }
    out
}

/// Whether the time to answer is limited.
pub fn timed(d: &Dialogue, node: usize) -> bool {
    d.nodes
        .get(node)
        .and_then(|n| n.word(0))
        .is_some_and(|w| f32::from_bits(w) >= 0.0)
}

/// A conversation played with given answers ([`play`]).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Played {
    pub steps: Vec<Step>,
    pub state: State,
    /// The answers the open choice has: `left`, `right`, `bottom`, `top`,
    /// `timeout`.
    pub can_answer: Vec<&'static str>,
    /// Values of the variables by number (`0x0e`).
    pub variables: BTreeMap<String, u32>,
}

/// The option an answer names: `left`, `right`, `bottom`, `top`, `timeout`.
pub fn answer(text: &str) -> Result<usize> {
    let text = text.trim().to_lowercase();
    if text == "timeout" {
        return Ok(OPTION_TIMEOUT);
    }
    super::read::PLACES
        .iter()
        .position(|p| *p == text)
        .map(|p| PLAYER_OPTIONS[p])
        .ok_or_else(|| {
            Error::InvalidArgument(format!(
                "`{text}` is not an answer: left, right, bottom, top or timeout"
            ))
        })
}

/// Name of an option as [`answer`] reads it.
pub fn answer_name(option: usize) -> &'static str {
    PLAYER_OPTIONS
        .iter()
        .position(|&o| o == option)
        .map_or("timeout", |p| super::read::PLACES[p])
}

/// Plays `d` from its start with `answers` in order, up to the first choice
/// without one. `start` gives variables their values by number (`"0x0E"`,
/// `"14"`).
pub fn play(d: &Dialogue, answers: &[String], start: &BTreeMap<String, u32>) -> Result<Played> {
    let mut values = BTreeMap::new();
    for (name, value) in start {
        let number = match name.trim().strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => name.trim().parse().ok(),
        }
        .ok_or_else(|| {
            Error::InvalidArgument(format!("`{name}` is not the number of a variable"))
        })?;
        values.insert(number, *value);
    }
    let mut answers = answers.iter();
    let mut run = Run::start(d, values);
    while run.log.len() < 500 {
        match run.state {
            State::Line { .. } => run.next(d),
            State::Choice { .. } => match answers.next() {
                Some(a) => run.choose(d, answer(a)?)?,
                None => break,
            },
            State::Ended | State::Endless { .. } => break,
        }
    }
    let can_answer = match run.state {
        State::Choice { node } => options(d, node).into_iter().map(answer_name).collect(),
        _ => Vec::new(),
    };
    Ok(Played {
        steps: run.log,
        state: run.state,
        can_answer,
        variables: run
            .variables
            .iter()
            .map(|(k, v)| (format!("{k:#04x}"), *v))
            .collect(),
    })
}
