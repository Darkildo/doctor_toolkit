//! The "variables" of dialogue nodes: numbers of questions the game answers
//! and of things it does (`docs/analysis/handing-out.md` §7.2).
//!
//! A condition node reads one (`0x006EBFF0` for booleans, `0x006EB7B0` for
//! integers), an assignment writes one (`0x006EB980`). The lists below are
//! the cases of the two switches in the game's code
//! (`research/dialogue_exe.py`): any other number reads as false and writes
//! nothing. What a number means is said only where the code or the game
//! shows it.

use serde::Serialize;

use crate::resource::dlg::{
    Dialogue, KIND_ASSIGN, KIND_CHOICE, KIND_END, KIND_LINE, KIND_SET_FLAG, KIND_SET_FLAG_B, Test,
};

/// The first of the NPC's flags as a variable: flag `f` is read as `0x0C + f`.
pub const FIRST_FLAG: u32 = 0x0C;
/// Number of flags that can be read (`0x0C`..`0x12`).
pub const FLAGS: u32 = 7;
/// What the payload of a flag node (kind 0x20) adds to the flag.
pub const FLAG_BASE: u32 = 0x13;
/// The flag most dialogues of the game keep "we have talked" in, and test
/// first (105 of 143).
pub const FLAG_MET: u32 = 2;
/// Written before the first line or choice by 41 of the 45 dialogues with a
/// choice; without them the game does not show the menu.
pub const OPENING: [u32; 2] = [0x49, 0x30];
/// The only integer the game answers: the city chosen at the ticket agent.
pub const CITY: u32 = 0x5D;

/// The three results a conversation gives to the logic: the NPC sends the
/// message `ChangeNPCSettings` or `ChangeDialog` names for it.
pub const RESULTS: [u32; 3] = [0x23, 0x27, 0x24];

const READ_BOOL: &[u32] = &[
    0x00, 0x01, 0x02, 0x05, 0x09, 0x0A, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x21, 0x25, 0x2B,
    0x2F, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x3B, 0x3C, 0x3D, 0x42, 0x43, 0x45, 0x46, 0x48,
    0x4A, 0x4C, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5B,
];
const WRITE_BOOL: &[u32] = &[
    0x03, 0x08, 0x23, 0x24, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x2C, 0x2D, 0x2E, 0x30, 0x31, 0x39, 0x3A,
    0x47, 0x49, 0x4B, 0x5A, 0x5C, 0x5E,
];

/// Whether the game answers a condition about `variable` of a value type
/// (0 bool, 1 int, 2 float).
pub fn readable(value_type: u32, variable: u32) -> bool {
    match value_type {
        0 => READ_BOOL.contains(&variable),
        1 => variable == CITY,
        _ => false,
    }
}

/// Whether the game does anything when `variable` is assigned.
pub fn writable(value_type: u32, variable: u32) -> bool {
    value_type == 0 && WRITE_BOOL.contains(&variable)
}

/// The variables a condition can ask about (booleans).
pub fn readable_list() -> &'static [u32] {
    READ_BOOL
}

/// The variables an assignment can write (booleans).
pub fn writable_list() -> &'static [u32] {
    WRITE_BOOL
}

/// What is known about a variable, in a few words.
pub fn about(variable: u32) -> Option<&'static str> {
    Some(match variable {
        0x00 | 0x02 => "pressure is inside the target interval",
        0x01 => "pressure is below the target interval",
        0x09 => "the player can afford the bribe",
        0x0E => "NPC flag 2: in most dialogues \"we have talked before\"",
        0x0C..=0x12 => "flag of the NPC, set by the flag nodes",
        0x21 => "the venue belongs to the Corleone family",
        0x23 => "result 1: the NPC sends its success message",
        0x27 => "result 2: the NPC sends its second message",
        0x24 => "result 3: the NPC sends its third message",
        0x2E => "pay the bribe",
        0x30 => "opening: start a one-second fade",
        0x31 => "reverse the fade started by 0x30",
        0x35 => "the NPC has a leader",
        0x39 => "attach the NPC to the player as a follower if eligible",
        0x3A => "detach the NPC from the leader",
        0x48 => "the NPC is linked to a pending job",
        0x49 => "opening: activate the F2F interface before the first line",
        0x4A => "the NPC can be hired into a vacant soldier slot",
        0x4B => "hire the NPC as a soldier if eligible",
        0x4C => "the family member can join the player's crew",
        0x4E => "the NPC is linked to an accepted job",
        0x5A => "request the recruit's details screen",
        0x5B => "another unlocked city is available for travel",
        0x5C => "request travel to the selected city",
        0x5E => "activate the F2F interface with the alternate HUD mode",
        CITY => "the city chosen at the ticket agent (hash)",
        _ => return None,
    })
}

/// A variable a dialogue uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Used {
    pub variable: u32,
    pub read: bool,
    pub written: bool,
    pub about: Option<&'static str>,
}

/// What a node does to or asks of the state: `(variable, value)`; for flag
/// nodes the variable the flag is read as.
pub(super) fn written(d: &Dialogue, node: usize) -> Option<(u32, u32)> {
    let n = d.nodes.get(node)?;
    match n.kind {
        KIND_SET_FLAG => {
            let flag = n.word(0)?.checked_sub(FLAG_BASE)?;
            Some((FIRST_FLAG + flag, 1))
        }
        KIND_ASSIGN => Test::of(n).map(|t| (t.variable, t.raw_value)),
        _ => None,
    }
}

/// The condition of a node, if it is one.
pub(super) fn tested(d: &Dialogue, node: usize) -> Option<Test> {
    let n = d.nodes.get(node)?;
    match n.kind {
        KIND_LINE | KIND_CHOICE | KIND_END | KIND_ASSIGN | KIND_SET_FLAG | KIND_SET_FLAG_B => None,
        _ => Test::of(n),
    }
}

/// The variables of a dialogue, by number.
pub fn used(d: &Dialogue) -> Vec<Used> {
    let mut out: std::collections::BTreeMap<u32, Used> = Default::default();
    let mut add = |variable: u32, read: bool| {
        let u = out.entry(variable).or_insert(Used {
            variable,
            read: false,
            written: false,
            about: about(variable),
        });
        u.read |= read;
        u.written |= !read;
    };
    for i in 0..d.nodes.len() {
        if let Some(t) = tested(d, i) {
            add(t.variable, true);
        }
        if let Some((variable, _)) = written(d, i) {
            add(variable, false);
        }
    }
    out.into_values().collect()
}
