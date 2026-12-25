//! What a script uses that the game does not have, with the line.
//!
//! The game says nothing about an unknown name: it is nil, the call fails
//! and the script stops there (`docs/formats/lua.md` §4). The names a script
//! may use are the functions and tables of the game
//! ([`crate::game_types::lua_api`]), what the script sets itself, and what
//! the other scripts set: all scripts share one Lua state.
//!
//! The bytecode is read, not the text, so a chunk made elsewhere is checked
//! as well. A name made at run time (`_G[name]`) is not seen.

use std::collections::BTreeSet;
use std::fmt;

use serde::Serialize;

use crate::Result;
use crate::game::GameInstance;
use crate::game_types::lua_api::{LuaTableKind, lua_api};
use crate::resource::lua::opcodes::{MAXSTACK, Op, ins};
use crate::resource::lua::{Chunk, Constant, Proto, TYPE_LUA};
use crate::workspace::Workspace;

/// How a script uses a name that is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Use {
    /// Called: the script stops there.
    Call,
    /// Indexed (`os.time`): the script stops there.
    Index,
    /// Only read: the value is nil.
    Read,
}

/// A name the game does not have.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Unknown {
    /// Source line, 0 when the chunk does not say.
    pub line: u32,
    /// As the script writes it: `PlayEmxx`, `string.gmatch`.
    pub name: String,
    #[serde(rename = "use")]
    pub how: Use,
}

impl Unknown {
    /// Whether the script stops at this place.
    pub fn stops(&self) -> bool {
        self.how != Use::Read
    }
}

impl fmt::Display for Unknown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { line, name, how } = self;
        match how {
            Use::Call => write!(f, "line {line}: the game has no function `{name}`"),
            Use::Index => write!(f, "line {line}: the game has no table `{name}`"),
            Use::Read => write!(f, "line {line}: `{name}` is never set: its value is nil"),
        }
    }
}

/// Global names scripts set, besides those of the game itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Globals(BTreeSet<String>);

impl Globals {
    /// Adds the globals `chunk` sets.
    pub fn add(&mut self, chunk: &Chunk) {
        set_by(&chunk.main, &mut self.0);
    }

    /// What the scripts of `stream`, of the stream that is always loaded and
    /// of the workspace set.
    pub fn of_game(
        game: &GameInstance,
        ws: Option<&Workspace>,
        stream: Option<&str>,
    ) -> Result<Self> {
        let mut out = Self::default();
        let mut streams = vec![super::deploy::TEMPLATE_STREAM];
        streams.extend(stream.filter(|s| *s != super::deploy::TEMPLATE_STREAM));
        for name in streams {
            let Some(index) = game.find_stream(name) else {
                continue;
            };
            let file = game.open_stream(index)?;
            for (i, r) in file.layout().resources.iter().enumerate() {
                if r.header.type_id == TYPE_LUA
                    && let Ok(chunk) = Chunk::parse(&file.resource_data(i)?)
                {
                    out.add(&chunk);
                }
            }
        }
        for change in ws.iter().flat_map(|ws| ws.changes()) {
            if change.key.type_id == TYPE_LUA
                && let Some(ws) = ws
                && let Some(data) = ws.data(&change.key)?
                && let Ok(chunk) = Chunk::parse(&data)
            {
                out.add(&chunk);
            }
        }
        Ok(out)
    }
}

fn string(p: &Proto, i: u32) -> Option<String> {
    match p.constants.get(i as usize) {
        Some(Constant::String(s)) => Some(String::from_utf8_lossy(s).into_owned()),
        _ => None,
    }
}

fn set_by(p: &Proto, out: &mut BTreeSet<String>) {
    for &i in &p.code {
        if ins::op(i) == Some(Op::SetGlobal) {
            out.extend(string(p, ins::bx(i)));
        }
    }
    for child in &p.protos {
        set_by(child, out);
    }
}

fn read_by(p: &Proto, out: &mut BTreeSet<String>) {
    for &i in &p.code {
        if ins::op(i) == Some(Op::GetGlobal) {
            out.extend(string(p, ins::bx(i)));
        }
    }
    for child in &p.protos {
        read_by(child, out);
    }
}

/// The global names `chunk` reads and does not set itself.
pub fn used_globals(chunk: &Chunk) -> BTreeSet<String> {
    let (mut read, mut set) = (BTreeSet::new(), BTreeSet::new());
    read_by(&chunk.main, &mut read);
    set_by(&chunk.main, &mut set);
    read.retain(|n| !set.contains(n));
    read
}

/// Calls `f` with every string constant of `chunk`.
pub fn strings(chunk: &Chunk, f: &mut dyn FnMut(&str)) {
    fn walk(p: &Proto, f: &mut dyn FnMut(&str)) {
        for c in &p.constants {
            if let Constant::String(s) = c
                && let Ok(s) = std::str::from_utf8(s)
            {
                f(s);
            }
        }
        for child in &p.protos {
            walk(child, f);
        }
    }
    walk(&chunk.main, f);
}

/// How the value loaded into register `a` before `rest` is used, and the
/// constant key when it is indexed. Its arguments and operands go into the
/// registers above it, so the first instruction that names the register
/// decides.
fn first_use(p: &Proto, a: u32, rest: &[u32]) -> (Use, Option<String>) {
    let key = |rk: u32| rk.checked_sub(MAXSTACK).and_then(|k| string(p, k));
    for &i in rest {
        let Some(op) = ins::op(i) else { break };
        match op {
            Op::Call | Op::TailCall if ins::a(i) == a => return (Use::Call, None),
            // An argument of a call of a lower register.
            Op::Call | Op::TailCall if ins::a(i) < a => break,
            Op::GetTable | Op::SelfOp if ins::b(i) == a => return (Use::Index, key(ins::c(i))),
            Op::SetTable if ins::a(i) == a => return (Use::Index, None),
            Op::Eq | Op::Lt | Op::Le | Op::Jmp => {}
            _ if ins::a(i) == a => break,
            _ => {}
        }
    }
    (Use::Read, None)
}

fn walk(p: &Proto, known: &BTreeSet<String>, out: &mut BTreeSet<Unknown>) {
    let api = lua_api();
    for (pc, &i) in p.code.iter().enumerate() {
        if ins::op(i) != Some(Op::GetGlobal) {
            continue;
        }
        let Some(name) = string(p, ins::bx(i)) else {
            continue;
        };
        let line = p.line_info.get(pc).copied().unwrap_or(0);
        let (how, key) = first_use(p, ins::a(i), &p.code[pc + 1..]);
        if known.contains(&name) {
            continue;
        }
        let table = api
            .tables
            .iter()
            .find(|t| t.name == name && t.kind != LuaTableKind::Metatable);
        if let Some(table) = table {
            // A member the table does not have.
            if let Some(key) = key
                && matches!(table.kind, LuaTableKind::Library | LuaTableKind::Global)
                && name != "_G"
                && api.function(&name, &key).is_none()
                && api.functions.iter().any(|f| f.owner == name)
                && !is_value(&name, &key)
            {
                out.insert(Unknown {
                    line,
                    name: match table.kind {
                        LuaTableKind::Global => format!("{name}:{key}"),
                        _ => format!("{name}.{key}"),
                    },
                    how: Use::Call,
                });
            }
            continue;
        }
        if api.function("", &name).is_none() && api.function("_G", &name).is_none() {
            out.insert(Unknown { line, name, how });
        }
    }
    for child in &p.protos {
        walk(child, known, out);
    }
}

/// Members of the libraries that are not functions.
fn is_value(table: &str, key: &str) -> bool {
    matches!((table, key), ("math", "pi"))
}

/// The names `chunk` uses that neither the game, nor the script, nor
/// `others` have, in the order of the lines.
pub fn unknown(chunk: &Chunk, others: &Globals) -> Vec<Unknown> {
    let mut known = others.0.clone();
    set_by(&chunk.main, &mut known);
    known.insert("_VERSION".into());
    let mut out = BTreeSet::new();
    walk(&chunk.main, &known, &mut out);
    out.into_iter().collect()
}

/// Of `found`, what the script did not use before (`had`): the scripts of
/// the game call functions the release does not have.
pub fn new_ones(found: Vec<Unknown>, had: &[Unknown]) -> Vec<Unknown> {
    let had: BTreeSet<(&str, Use)> = had.iter().map(|u| (u.name.as_str(), u.how)).collect();
    found
        .into_iter()
        .filter(|u| !had.contains(&(u.name.as_str(), u.how)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::lua::compile;

    fn check(source: &str) -> Vec<String> {
        let chunk = compile(source.as_bytes(), b"@t.lua", 4).unwrap();
        unknown(&chunk, &Globals::default())
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn functions_of_the_game_and_of_the_script_are_known() {
        let source = "function mine(x) return x end\n\
                      local function own() end\n\
                      own() mine(1)\n\
                      SendMessage('a')\n\
                      print(string.format('%d', math.pi), table.getn({}))\n\
                      local g = GroupManager:FindGroup('x')\n\
                      if state == nil then state = {} end\n\
                      state.x = 1";
        assert_eq!(check(source), Vec::<String>::new());
    }

    #[test]
    fn unknown_names_are_told_with_their_line() {
        assert_eq!(
            check(
                "SendMessage('a')\n\nSendMesage(1, f and 2)\nlocal t = os.time()\n\
                 for w in string.gmatch('a', 'b') do end\nSendMessage(nme)"
            ),
            [
                "line 3: the game has no function `SendMesage`",
                "line 3: `f` is never set: its value is nil",
                "line 4: the game has no table `os`",
                "line 5: the game has no function `string.gmatch`",
                "line 6: `nme` is never set: its value is nil",
            ]
        );
    }

    #[test]
    fn names_of_other_scripts_are_known() {
        let mut others = Globals::default();
        others.add(&compile(b"function shared() end", b"@o.lua", 4).unwrap());
        let chunk = compile(b"shared()\nother()", b"@t.lua", 4).unwrap();
        let found = unknown(&chunk, &others);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].name.as_str()), (2, "other"));
        assert_eq!(new_ones(found.clone(), &found), []);
    }
}
