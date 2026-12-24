//! A conversation as a person reads it: who says what, what can be answered
//! and where each answer leads, from top to bottom.

use serde::Serialize;

use super::{Catalog, DialogueRef, PLAYER_VOICE, SpeechLine, Usage, lookup, run, variables};
use crate::game::GameInstance;
use crate::resource::dlg::{
    self, Dialogue, KIND_CHOICE, KIND_END, KIND_LINE, KIND_SET_FLAG_B, LINE_EVENT, LINE_SPEAKER,
    OPTION_TIMEOUT, PLAYER_OPTIONS,
};
use crate::resource::lh2::StringTable;
use crate::resource::speech;
use crate::workspace::Workspace;

/// Where an option stands on the screen, by its place.
pub const PLACES: [&str; 4] = ["left", "right", "bottom", "top"];

/// One node in reading order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    pub node: usize,
    #[serde(flatten)]
    pub what: What,
    /// The node the conversation goes to when it is not the next part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goes_to: Option<usize>,
    /// Something other than the part above leads here.
    pub entered: bool,
    /// The conversation never gets here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unreachable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "what", rename_all = "snake_case")]
pub enum What {
    Line {
        speaker: u32,
        /// The character's name; none when several have this dialogue.
        who: Option<String>,
        event: String,
        text: Option<String>,
    },
    Choice {
        options: Vec<Answer>,
        /// Seconds to answer when the time is limited, and what follows.
        #[serde(skip_serializing_if = "Option::is_none")]
        seconds: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        timeout: Option<usize>,
    },
    Condition {
        variable: u32,
        about: Option<&'static str>,
        /// `== true`, `< 3`.
        test: String,
        met: Option<usize>,
        otherwise: Option<usize>,
    },
    Set {
        variable: u32,
        about: Option<&'static str>,
        value: String,
    },
    Other {
        text: String,
    },
    End,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Answer {
    /// 0 left, 1 right, 2 bottom, 3 top.
    pub place: usize,
    pub label: Option<String>,
    pub text: Option<String>,
    pub to: Option<usize>,
}

/// What the texts of a dialogue are read from.
#[derive(Clone, Copy)]
pub struct Texts<'a> {
    pub catalog: &'a Catalog,
    pub game: &'a GameInstance,
    pub ws: Option<&'a Workspace>,
    /// The string table of the language, and its code.
    pub strings: Option<&'a StringTable>,
    pub language: &'a str,
}

impl Catalog {
    /// The recorded line a speaker says for an event: from the first of its
    /// chatter sets that has the event, as the game looks for it; the likely
    /// one of [`Self::candidates`] when the speaker is not known.
    pub fn said(&self, usages: &[Usage], speaker: u32, event: u32) -> Option<&SpeechLine> {
        let voices = match speaker {
            1 => vec![PLAYER_VOICE],
            _ => usages
                .first()
                .map(|u| self.voices_of(u))
                .unwrap_or_default(),
        };
        voices
            .iter()
            .filter_map(|id| self.voices.get(id))
            .find_map(|v| self.lines(event).iter().find(|l| v.places.contains(&l.chv)))
            .or_else(|| {
                let near: Vec<usize> = usages.iter().map(|u| u.stream).collect();
                self.candidates(event, speaker, &near).into_iter().next()
            })
    }

    /// The name of the character a dialogue belongs to, when it is one.
    pub fn character_name(&self, usages: &[Usage]) -> Option<String> {
        let mut names: Vec<&str> = usages
            .iter()
            .filter_map(|u| Some(self.character_of(u)?.name.as_str()))
            .collect();
        names.sort_unstable();
        names.dedup();
        match names.as_slice() {
            [one] => Some((*one).to_owned()),
            _ => None,
        }
    }
}

impl Texts<'_> {
    /// The words of an event said by a speaker, in the language or English.
    pub fn words(&self, usages: &[Usage], speaker: u32, event: u32) -> Option<String> {
        let line = self.catalog.said(usages, speaker, event)?;
        let table = self
            .catalog
            .subtitles_of(self.game, self.ws, line.entries.first()?)
            .ok()??;
        let column = speech::language_column(&table, self.language)
            .or_else(|| speech::language_column(&table, "en"))?;
        table.strings.get(column)?.first().cloned()
    }
}

/// The nodes in reading order: along the first branch of every node, then
/// what the other branches lead to; nodes nobody gets to at the end.
pub fn order(d: &Dialogue) -> Vec<usize> {
    let n = d.nodes.len();
    let mut seen = vec![false; n];
    let mut out = Vec::with_capacity(n);
    let walk = |from: usize, seen: &mut Vec<bool>, out: &mut Vec<usize>| {
        let mut todo = vec![from];
        while let Some(i) = todo.pop() {
            // The end is read last.
            if d.nodes[i].kind == KIND_END || std::mem::replace(&mut seen[i], true) {
                continue;
            }
            out.push(i);
            let kids = &d.nodes[i].children;
            // Of a condition the met branch reads on, as it is written first.
            let mut kids: Vec<usize> = match variables::tested(d, i) {
                Some(_) => kids.iter().rev().flatten().copied().collect(),
                None => kids.iter().flatten().copied().collect(),
            };
            kids.reverse();
            todo.extend(kids);
        }
    };
    if n > 0 {
        walk(0, &mut seen, &mut out);
    }
    for i in 0..n {
        if d.nodes[i].kind != KIND_END {
            walk(i, &mut seen, &mut out);
        }
    }
    out.extend((0..n).filter(|&i| d.nodes[i].kind == KIND_END));
    out
}

/// Reads a dialogue. `usages` say whose it is.
pub fn read(texts: &Texts<'_>, dialogue: &DialogueRef, d: &Dialogue) -> Vec<Part> {
    let usages = texts.catalog.usages_of(dialogue);
    let who = texts.catalog.character_name(usages);
    let reached = super::check::reached(d);
    let order = order(d);
    let mut out: Vec<Part> = Vec::with_capacity(order.len());
    for (k, &node) in order.iter().enumerate() {
        let n = &d.nodes[node];
        let child = |b: usize| n.children.get(b).copied().flatten();
        let mut goes_to = child(0).filter(|&c| order.get(k + 1) != Some(&c));
        let what = match n.kind {
            KIND_LINE => {
                let speaker = n.word(LINE_SPEAKER).unwrap_or(0);
                let event = n.word(LINE_EVENT).unwrap_or(0);
                What::Line {
                    speaker,
                    who: who.clone().filter(|_| speaker == 2),
                    event: texts.catalog.event_name(event),
                    text: texts.words(usages, speaker, event),
                }
            }
            KIND_CHOICE => {
                goes_to = None;
                let options = PLAYER_OPTIONS
                    .iter()
                    .enumerate()
                    .filter_map(|(place, &slot)| {
                        let label = d.option_label(node, slot);
                        let to = child(slot);
                        (label.is_some() || to.is_some()).then(|| Answer {
                            place,
                            label: label.map(str::to_owned),
                            text: label.and_then(|l| lookup(texts.strings?, l)),
                            to,
                        })
                    })
                    .collect();
                let timed = run::timed(d, node);
                What::Choice {
                    options,
                    seconds: timed.then(|| f32::from_bits(n.word(0).unwrap_or(0))),
                    timeout: child(OPTION_TIMEOUT).filter(|_| timed),
                }
            }
            KIND_END => What::End,
            KIND_SET_FLAG_B => What::Other {
                text: dlg::summary(d, node),
            },
            kind => {
                if let Some(t) = variables::tested(d, node) {
                    goes_to = None;
                    let sign = match kind {
                        3 => "!=",
                        4 => "<",
                        5 => ">",
                        _ => "==",
                    };
                    What::Condition {
                        variable: t.variable,
                        about: variables::about(t.variable),
                        test: format!("{sign} {}", t.value()),
                        met: child(1),
                        otherwise: child(0),
                    }
                } else if let Some((variable, value)) = variables::written(d, node) {
                    What::Set {
                        variable,
                        about: variables::about(variable),
                        value: dlg::Test::of(n)
                            .map_or_else(|| (value != 0).to_string(), |t| t.value()),
                    }
                } else {
                    What::Other {
                        text: dlg::summary(d, node),
                    }
                }
            }
        };
        let above = k.checked_sub(1).map(|p| order[p]);
        out.push(Part {
            node,
            what,
            goes_to,
            entered: d.parents(node).iter().any(|&(p, _)| Some(p) != above),
            unreachable: !reached[node],
        });
    }
    out
}

/// The conversation as lines of text.
pub fn text(parts: &[Part]) -> String {
    use std::fmt::Write;
    let to = |n: Option<usize>| n.map_or_else(|| "nowhere".to_owned(), |n| format!("#{n}"));
    let mut out = String::new();
    for p in parts {
        let mark = if p.unreachable {
            " (never reached)"
        } else {
            ""
        };
        let _ = write!(out, "{:>5} ", format!("#{}", p.node));
        let _ = match &p.what {
            What::Line {
                speaker,
                who,
                event,
                text,
            } => {
                let who = match (speaker, who) {
                    (1, _) => "PLAYER",
                    (_, Some(w)) => w,
                    _ => "NPC",
                };
                match text {
                    Some(t) => write!(out, "{who}: {t}  [{event}]"),
                    None => write!(out, "{who}: (no text)  [{event}]"),
                }
            }
            What::Choice {
                options,
                seconds,
                timeout,
            } => {
                let _ = match seconds {
                    Some(s) => write!(out, "ANSWER ({s} s, then {}){mark}", to(*timeout)),
                    None => write!(out, "ANSWER{mark}"),
                };
                for o in options {
                    let text = o.text.as_deref().or(o.label.as_deref());
                    let _ = write!(
                        out,
                        "\n        {:>6}: {} -> {}",
                        PLACES[o.place],
                        text.unwrap_or("(no text)"),
                        to(o.to)
                    );
                }
                let _ = writeln!(out);
                continue;
            }
            What::Condition {
                variable,
                about,
                test,
                met,
                otherwise,
            } => write!(
                out,
                "if {variable:#04x} {test} -> {}, else -> {}{}",
                to(*met),
                to(*otherwise),
                about.map(|a| format!("  ({a})")).unwrap_or_default()
            ),
            What::Set {
                variable,
                about,
                value,
            } => write!(
                out,
                "set {variable:#04x} = {value}{}",
                about.map(|a| format!("  ({a})")).unwrap_or_default()
            ),
            What::Other { text } => write!(out, "{text}"),
            What::End => write!(out, "END"),
        };
        if let Some(t) = p.goes_to {
            let _ = write!(out, " -> #{t}");
        }
        let _ = writeln!(out, "{mark}");
    }
    out
}
