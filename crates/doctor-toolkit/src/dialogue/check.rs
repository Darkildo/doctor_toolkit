//! What is wrong with a dialogue: a conversation that cannot end, nodes
//! nobody gets to, texts and recordings that are not there, variables the
//! game does not know.
//!
//! [`check`] looks at one tree. What a tree names (strings, speech events) is
//! looked up through [`Facts`], so that callers with a different view of the
//! game (the catalog of the dialogue editor, the check of a workspace) use
//! the same rules. An error is something the game cannot get through; a
//! warning is something the player will miss, or something the dialogues of
//! the game hardly ever do; a note is what they do as well.

use std::collections::HashMap;

use serde::Serialize;

use super::variables;
use crate::resource::dlg::{
    self, CHOICE_SLOTS, Dialogue, KIND_ASSIGN, KIND_CHOICE, KIND_END, KIND_LINE, KIND_SET_FLAG,
    LINE_EVENT, LINE_SPEAKER, OPTION_TIMEOUT, PLAYER_OPTIONS, Test,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
    /// Worth knowing: dialogues of the game do it too.
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub level: Level,
    /// Short name of the rule (`unreachable`, `no_text`).
    pub code: &'static str,
    pub node: Option<usize>,
    pub text: String,
    /// What it is about without node numbers, to tell an old issue from a
    /// new one when nodes moved ([`new_issues`]).
    #[serde(skip)]
    key: String,
}

/// What is known about the sound of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sound {
    Heard,
    /// Nothing is heard, and why.
    Silent(String),
    /// Only silence is heard until the line is recorded.
    Placeholder(String),
    /// Nothing may be heard: the character is not known to have the event.
    Unsure(String),
}

/// Where a check looks up what the tree names; `None`: that is not checked.
#[derive(Default, Clone, Copy)]
pub struct Facts<'a> {
    /// The sound of an event said by a speaker (1 the player, 2 the NPC).
    pub sound: Option<&'a dyn Fn(u32, u32) -> Sound>,
    /// A string in every language: `(language, text)`; `None` where the
    /// table does not have it.
    #[allow(clippy::type_complexity)]
    pub text: Option<&'a dyn Fn(&str) -> Vec<(String, Option<String>)>>,
}

/// The nodes the conversation can get to.
pub fn reached(d: &Dialogue) -> Vec<bool> {
    let mut seen = vec![false; d.nodes.len()];
    let mut todo = Vec::from_iter((!d.nodes.is_empty()).then_some(0));
    while let Some(i) = todo.pop() {
        if !std::mem::replace(&mut seen[i], true) {
            todo.extend(d.nodes[i].children.iter().flatten().filter(|&&c| !seen[c]));
        }
    }
    seen
}

/// The nodes the conversation can end from: those that lead to an end node,
/// or have a branch that leads nowhere. Of a choice only the answers that can
/// be given count, not its unused places.
fn can_end(d: &Dialogue) -> Vec<bool> {
    let ends = |i: usize| {
        let n = &d.nodes[i];
        if n.kind == KIND_CHOICE {
            return super::run::options(d, i)
                .iter()
                .any(|&o| n.children.get(o).copied().flatten().is_none());
        }
        n.kind == KIND_END || n.children.is_empty() || n.children.iter().any(Option::is_none)
    };
    let mut ok: Vec<bool> = (0..d.nodes.len()).map(ends).collect();
    let mut parents = vec![Vec::new(); d.nodes.len()];
    for (i, n) in d.nodes.iter().enumerate() {
        for &c in n.children.iter().flatten() {
            parents[c].push(i);
        }
    }
    let mut todo: Vec<usize> = (0..ok.len()).filter(|&i| ok[i]).collect();
    while let Some(i) = todo.pop() {
        for &p in &parents[i] {
            if !std::mem::replace(&mut ok[p], true) {
                todo.push(p);
            }
        }
    }
    ok
}

/// The choices the conversation can come to without writing `variable` first.
fn choices_without(d: &Dialogue, variable: u32) -> Vec<usize> {
    let mut seen = vec![false; d.nodes.len()];
    let mut todo = Vec::from_iter((!d.nodes.is_empty()).then_some(0));
    let mut out = Vec::new();
    while let Some(i) = todo.pop() {
        if std::mem::replace(&mut seen[i], true)
            || variables::written(d, i).is_some_and(|(v, _)| v == variable)
        {
            continue;
        }
        if d.nodes[i].kind == KIND_CHOICE {
            out.push(i);
            continue;
        }
        todo.extend(d.nodes[i].children.iter().flatten());
    }
    out.sort_unstable();
    out
}

/// Checks a dialogue. The errors come first, then by node.
pub fn check(d: &Dialogue, facts: Facts<'_>) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut add = |level, code, node: Option<usize>, key: String, text: String| {
        out.push(Issue {
            level,
            code,
            node,
            text,
            key,
        });
    };
    use Level::{Error, Note, Warning};
    if d.nodes.is_empty() {
        add(
            Error,
            "empty",
            None,
            String::new(),
            "the dialogue has no nodes".into(),
        );
        return out;
    }
    let reached = reached(d);
    let ending = can_end(d);
    for (node, group, what, groups) in d.missing_groups() {
        add(
            Error,
            "no_clips",
            Some(node),
            format!("{what} {group}"),
            format!(
                "line node {node}: the {what} animation group is {group}, the dialogue has {groups}"
            ),
        );
    }
    let endless = d.endless();
    for &node in &endless {
        add(
            Error,
            "endless",
            Some(node),
            dlg::summary(d, node),
            format!(
                "node {node} leads back to itself with no choice, condition or end on the way: \
                 the conversation never ends"
            ),
        );
    }
    // One message for the first node of a part without a way out.
    if endless.is_empty()
        && let Some(node) = (0..d.nodes.len()).find(|&i| reached[i] && !ending[i])
    {
        add(
            Error,
            "no_exit",
            Some(node),
            String::new(),
            format!("no way leads from node {node} to an end: the conversation never ends"),
        );
    }
    for variable in variables::OPENING {
        for node in choices_without(d, variable) {
            add(
                Warning,
                "no_opening",
                Some(node),
                format!("{variable}"),
                format!(
                    "choice node {node} can be reached before variable {variable:#04x} is set: \
                     the game may not show the menu"
                ),
            );
        }
    }
    for (i, node) in d.nodes.iter().enumerate() {
        if !reached[i] {
            // An end nobody gets to is what the rules above are about.
            if node.kind != KIND_END {
                add(
                    Warning,
                    "unreachable",
                    Some(i),
                    dlg::summary(d, i),
                    format!("node {i} ({}) is never reached", dlg::kind_name(node.kind)),
                );
            }
            continue;
        }
        if node.kind != KIND_CHOICE {
            for (k, _) in node
                .children
                .iter()
                .enumerate()
                .filter(|(_, c)| c.is_none())
            {
                add(
                    Warning,
                    "no_target",
                    Some(i),
                    format!("{} {k}", node.kind),
                    format!(
                        "node {i}: branch {k} leads nowhere; no dialogue of the game does this"
                    ),
                );
            }
        }
        match node.kind {
            KIND_LINE => {
                let (Some(speaker), Some(event)) = (node.word(LINE_SPEAKER), node.word(LINE_EVENT))
                else {
                    continue;
                };
                if !(1..=2).contains(&speaker) {
                    add(
                        Warning,
                        "speaker",
                        Some(i),
                        format!("{speaker}"),
                        format!(
                            "line node {i}: speaker {speaker} is neither the player nor the NPC"
                        ),
                    );
                }
                let (level, code, why) = match facts.sound.map(|f| f(speaker, event)) {
                    Some(Sound::Silent(why)) => (Warning, "no_sound", why),
                    Some(Sound::Unsure(why)) => (Note, "other_voice", why),
                    Some(Sound::Placeholder(why)) => (Note, "not_recorded", why),
                    _ => continue,
                };
                add(
                    level,
                    code,
                    Some(i),
                    format!("{speaker} {event:08x} {why}"),
                    format!("line node {i}: {why}"),
                );
            }
            KIND_CHOICE => choice(d, i, facts, &mut add),
            KIND_SET_FLAG => {
                let flag = node.word(0).unwrap_or(0).wrapping_sub(variables::FLAG_BASE);
                if flag >= variables::FLAGS {
                    add(
                        Warning,
                        "unknown_variable",
                        Some(i),
                        format!("flag {flag}"),
                        format!("node {i}: the NPC has no flag {}", flag as i32),
                    );
                }
            }
            _ => {}
        }
        if let Some(t) = variables::tested(d, i)
            && !variables::readable(t.value_type, t.variable)
        {
            add(
                Warning,
                "unknown_variable",
                Some(i),
                format!("read {} {}", t.value_type, t.variable),
                format!(
                    "condition node {i}: the game has no answer for variable {:#04x} (type {}), it \
                     reads as 0",
                    t.variable, t.value_type
                ),
            );
        }
        if node.kind == KIND_ASSIGN
            && let Some(t) = Test::of(node)
            && !variables::writable(t.value_type, t.variable)
        {
            add(
                Warning,
                "unknown_variable",
                Some(i),
                format!("write {} {}", t.value_type, t.variable),
                format!(
                    "assignment node {i}: the game does nothing when variable {:#04x} (type {}) \
                     is set",
                    t.variable, t.value_type
                ),
            );
        }
    }
    out.sort_by_key(|i| (i.level, i.node));
    out
}

/// Whether every way from node `at` comes back to `choice` without a line on
/// it.
fn unseen(d: &Dialogue, choice: usize, at: usize) -> bool {
    let mut seen = vec![false; d.nodes.len()];
    let mut todo = vec![at];
    while let Some(i) = todo.pop() {
        if i == choice || std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let n = &d.nodes[i];
        if matches!(n.kind, KIND_LINE | KIND_CHOICE | KIND_END)
            || n.children.is_empty()
            || n.children.contains(&None)
        {
            return false;
        }
        todo.extend(n.children.iter().flatten());
    }
    true
}

fn choice(
    d: &Dialogue,
    i: usize,
    facts: Facts<'_>,
    add: &mut impl FnMut(Level, &'static str, Option<usize>, String, String),
) {
    use Level::{Error, Note, Warning};
    let node = &d.nodes[i];
    let target = |o: usize| node.children.get(o).copied().flatten();
    let shown: Vec<usize> = (0..CHOICE_SLOTS)
        .filter(|&o| o != OPTION_TIMEOUT && d.option_label(i, o).is_some())
        .collect();
    let timed = super::run::timed(d, i);
    if !shown.iter().any(|&o| target(o).is_some()) && !(timed && target(OPTION_TIMEOUT).is_some()) {
        add(
            Error,
            "no_options",
            Some(i),
            String::new(),
            format!("choice node {i} has no option that leads anywhere"),
        );
    }
    for o in PLAYER_OPTIONS {
        match (d.option_label(i, o), target(o)) {
            (Some(label), None) => add(
                Warning,
                "no_target",
                Some(i),
                label.to_owned(),
                format!("choice node {i}: option {o} (`{label}`) leads nowhere"),
            ),
            (None, Some(t)) => add(
                Warning,
                "no_label",
                Some(i),
                format!("{o}"),
                format!("choice node {i}: option {o} leads to node {t} but has no text to show"),
            ),
            (Some(label), Some(t)) if unseen(d, i, t) => add(
                Warning,
                "unseen_answer",
                Some(i),
                label.to_owned(),
                format!(
                    "choice node {i}: option {o} (`{label}`) comes back to the choice with \
                     nothing said: nothing changes on the screen, and results are told to the \
                     game only when the conversation is over"
                ),
            ),
            _ => {}
        }
    }
    if timed && target(OPTION_TIMEOUT).is_none() {
        add(
            Note,
            "no_timeout",
            Some(i),
            String::new(),
            format!(
                "choice node {i}: the time to answer is limited, but nothing follows when it is over"
            ),
        );
    }
    let Some(text) = facts.text else { return };
    for o in shown {
        let label = d.option_label(i, o).unwrap_or_default();
        let texts = text(label);
        let missing: Vec<&str> = texts
            .iter()
            .filter(|(_, t)| t.is_none())
            .map(|(l, _)| l.as_str())
            .collect();
        let empty: Vec<&str> = texts
            .iter()
            .filter(|(_, t)| t.as_ref().is_some_and(|t| t.trim().is_empty()))
            .map(|(l, _)| l.as_str())
            .collect();
        if missing.len() == texts.len() {
            add(
                Warning,
                "no_text",
                Some(i),
                label.to_owned(),
                format!("choice node {i}: option {o} shows `{label}`, which is in no string table"),
            );
            continue;
        }
        for (list, code, what) in [
            (missing, "no_text", "is not in the tables of"),
            (empty, "empty_text", "is empty in"),
        ] {
            if !list.is_empty() {
                add(
                    Warning,
                    code,
                    Some(i),
                    format!("{label} {}", list.join(" ")),
                    format!(
                        "choice node {i}: option {o} shows `{label}`, which {what} {}",
                        list.join(", ")
                    ),
                );
            }
        }
    }
}

/// The issues of `new` that `old` (those of the original) did not have.
pub fn new_issues(new: Vec<Issue>, old: &[Issue]) -> Vec<Issue> {
    let mut had: HashMap<(&str, String), usize> = HashMap::new();
    for i in old {
        *had.entry((i.code, i.key.clone())).or_default() += 1;
    }
    new.into_iter()
        .filter(|i| match had.get_mut(&(i.code, i.key.clone())) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .collect()
}

/// The texts of `issues` for a list about many resources: the nodes of one
/// conversation nobody gets to, and the menus the game may not show, are one
/// line each instead of a line for every node.
pub fn lines(issues: &[Issue]) -> Vec<String> {
    let mut out = Vec::new();
    let mut told: Vec<&str> = Vec::new();
    for i in issues {
        let what = match i.code {
            "unreachable" => "nodes nobody gets to",
            "no_opening" => {
                "choice nodes that can be reached before the variable of their menu is set \
                 (the game may not show it)"
            }
            _ => {
                out.push(i.text.clone());
                continue;
            }
        };
        if told.contains(&i.code) {
            continue;
        }
        told.push(i.code);
        let mut nodes: Vec<usize> = issues
            .iter()
            .filter(|o| o.code == i.code)
            .filter_map(|o| o.node)
            .collect();
        nodes.sort_unstable();
        nodes.dedup();
        if nodes.len() < 2 {
            out.push(i.text.clone());
            continue;
        }
        let shown: Vec<String> = nodes.iter().take(8).map(usize::to_string).collect();
        let more = match nodes.len().saturating_sub(8) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        out.push(format!(
            "{} {what}: {}{more}",
            nodes.len(),
            shown.join(", ")
        ));
    }
    out
}
