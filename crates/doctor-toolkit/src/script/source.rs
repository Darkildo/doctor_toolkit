//! The text of a script as an author works with it: the one it was compiled
//! from when the workspace keeps it ([`crate::workspace::sources`]), else
//! the decompiled one. Every surface shows and saves scripts through here.

use crate::game::{GameInstance, ResourceIndex};
use crate::import::file::FileTarget;

use crate::resource::lua::{self, Chunk, Comparison};
use crate::script::check::{self, Globals, Unknown};
use crate::script::deploy;
use crate::script::graph::StartSettings;
use crate::workspace::{
    NewSource, ResourceEdit, ResourceKey, Source, SourcedChange, StorageChoice, Workspace,
};
use crate::{Error, Result};

/// Where the text of a script comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The author's text the bytecode was compiled from.
    Kept,
    /// Made from the bytecode, and how exactly.
    Decompiled(Comparison),
}

/// The text of a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptText {
    pub text: String,
    pub origin: Origin,
    /// The workspace keeps a text, but of other bytecode: the script was
    /// changed elsewhere since it was written. [`Self::text`] is then the
    /// decompiled script as it is now.
    pub of_other: Option<String>,
}

impl ScriptText {
    /// Why the text is not the script; `None` when it is.
    pub fn problem(&self) -> Option<&str> {
        match &self.origin {
            Origin::Decompiled(Comparison::Different(why)) => Some(why),
            _ => None,
        }
    }

    /// The text is the whole script, so an edit of it may replace it.
    pub fn is_whole(&self) -> bool {
        self.problem().is_none()
    }

    /// What a surface says about the text that is kept but not shown.
    pub fn note(&self) -> Option<&'static str> {
        self.of_other.as_ref().map(|_| {
            "the workspace keeps a text of this script, but the bytecode was changed elsewhere \
             since: this is the script as it is now, decompiled"
        })
    }
}

/// The text of the script `key` with the bytecode `data`.
pub fn text(ws: Option<&Workspace>, key: &ResourceKey, data: &[u8]) -> Result<ScriptText> {
    let kept = ws.map_or(Ok(Source::None), |ws| ws.source_for(key, data))?;
    let of_other = match kept {
        Source::Of(text) => {
            return Ok(ScriptText {
                text,
                origin: Origin::Kept,
                of_other: None,
            });
        }
        Source::OfOther(text) => Some(text),
        Source::None => None,
    };
    Ok(ScriptText {
        of_other,
        ..decompiled(data)?
    })
}

/// The text of a script made from its bytecode.
pub fn decompiled(data: &[u8]) -> Result<ScriptText> {
    let round = lua::round_trip(&Chunk::parse(data)?);
    Ok(ScriptText {
        text: round.text(),
        origin: Origin::Decompiled(round.comparison),
        of_other: None,
    })
}

/// What [`save`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub changed: bool,
    pub functions: usize,
    pub instructions: usize,
    /// The script opens with this text; `false` when it is not UTF-8.
    pub kept: bool,
}

impl Saved {
    /// Lines for the person who saved it.
    pub fn notes(&self) -> Vec<String> {
        let mut out = vec![format!(
            "{} function(s), {} instruction(s)",
            self.functions, self.instructions
        )];
        if !self.kept {
            out.push(
                "the text is not UTF-8, so only the bytecode is recorded: keep the file, the \
                 script opens decompiled. Save the file as UTF-8 to keep its text"
                    .to_owned(),
            );
        }
        out
    }
}

/// Compiles `source` with the name and the numbers of the script `target`
/// and records the bytecode and the text as one operation.
pub fn save(
    game: &GameInstance,
    ws: &mut Workspace,
    target: &FileTarget,
    source: &[u8],
    label: &str,
) -> Result<Saved> {
    let old = Chunk::parse(&target.current(game, ws)?)?;
    let name = old.main.source.clone().unwrap_or_default();
    let compiled = lua::compile(source, &name, old.number_size)?;
    let data = compiled.to_bytes();
    let kept = std::str::from_utf8(source).is_ok();
    let key = target.key().clone();
    // A text the bytecode gives by itself (an export that nobody edited) is
    // not kept, and one of before is not of this script any more.
    let sources = if !kept {
        Vec::new()
    } else if lua::round_trip(&compiled).text().as_bytes() != source {
        vec![NewSource::new(key, source, &data)]
    } else if ws.source(&key).is_some() {
        vec![NewSource::forget(key)]
    } else {
        Vec::new()
    };
    let change = match target {
        FileTarget::Game {
            stream, resource, ..
        } => SourcedChange {
            edits: vec![(
                *stream,
                vec![ResourceEdit {
                    index: *resource,
                    data,
                    storage: StorageChoice::Keep,
                }],
            )],
            sources,
            ..SourcedChange::default()
        },
        FileTarget::Added(key) => SourcedChange {
            added: vec![(key.clone(), Some(data))],
            sources,
            ..SourcedChange::default()
        },
    };
    let seq = ws.change_with_sources(game, label, &change)?;
    Ok(Saved {
        changed: seq.is_some(),
        functions: compiled.main.function_count(),
        instructions: compiled.main.instruction_count(),
        kept,
    })
}

/// A script written as text, by its name in a stream.
#[derive(Debug, Clone, Copy)]
pub struct Writing<'a> {
    pub stream: usize,
    /// `hello` or `hello.lua`.
    pub name: &'a str,
    /// When it runs. `None` keeps what a script that is there has; a new one
    /// then runs when the level loads.
    pub start: Option<&'a StartSettings>,
    pub text: &'a [u8],
}

/// What [`write`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    pub key: ResourceKey,
    /// The file name of the chunk, `hello.lua`.
    pub file: String,
    /// Made now, with the object that runs it.
    pub created: bool,
    pub changed: bool,
    pub notes: Vec<String>,
    /// Names the text uses and the game does not have, of those the script
    /// did not use before.
    pub unknown: Vec<Unknown>,
}

/// The names `chunk`, the script `key` of `stream` or a new one, uses and
/// the game does not have; `had` is what the script was before.
pub fn unknown_names(
    game: &GameInstance,
    ws: Option<&Workspace>,
    stream: Option<usize>,
    chunk: &Chunk,
    had: Option<&Chunk>,
) -> Result<Vec<Unknown>> {
    let name = stream.map(|s| game.streams()[s].stream_name());
    let globals = Globals::of_game(game, ws, name.as_deref())?;
    let had = had.map(|c| check::unknown(c, &globals)).unwrap_or_default();
    Ok(check::new_ones(check::unknown(chunk, &globals), &had))
}

/// Writes a script as text: a new one with the object that runs it, or the
/// text of the one that has its name in the stream, a script of the game
/// included. One undoable operation.
pub fn write(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    writing: &Writing<'_>,
) -> Result<Written> {
    let Writing {
        stream,
        name,
        start,
        text,
    } = *writing;
    let bare = match name
        .len()
        .checked_sub(4)
        .and_then(|at| name.split_at_checked(at))
    {
        Some((bare, ext)) if ext.eq_ignore_ascii_case(".lua") => bare,
        _ => name,
    };
    let file = format!("{bare}.lua");
    let there = deploy::files(game, ws, stream)?
        .into_iter()
        .find(|(n, ..)| n.eq_ignore_ascii_case(&file));
    let utf8 = || {
        std::str::from_utf8(text).map_err(|_| {
            Error::InvalidArgument("the text of the script is not UTF-8: save it as UTF-8".into())
        })
    };
    let Some((file, key, added)) = there else {
        let on_load = StartSettings {
            on_load: true,
            ..StartSettings::default()
        };
        let start = start.unwrap_or(&on_load);
        let text = utf8()?;
        let chunk = lua::compile(text.as_bytes(), file.as_bytes(), lua::GAME_NUMBER_SIZE)?;
        let unknown = unknown_names(game, Some(ws), Some(stream), &chunk, None)?;
        let made = deploy::create_from_text(game, index, ws, stream, bare, start, text)?;
        return Ok(Written {
            key: made.key,
            file,
            created: true,
            changed: made.changed,
            notes: Vec::new(),
            unknown,
        });
    };
    let target = match added {
        true => FileTarget::Added(key.clone()),
        false => {
            let opened = game.open_stream(stream)?;
            let resource = key.find_in(opened.layout()).ok_or_else(|| {
                Error::InvalidArgument(format!("{key} is not in the game any more"))
            })?;
            FileTarget::game(game, stream, resource)?
        }
    };
    let old = Chunk::parse(&target.current(game, ws)?)?;
    let chunk_name = old.main.source.clone().unwrap_or_default();
    let chunk = lua::compile(text, &chunk_name, old.number_size)?;
    let unknown = unknown_names(game, Some(ws), Some(stream), &chunk, Some(&old))?;
    let (changed, notes) = match start {
        Some(_) if !added => {
            return Err(Error::InvalidArgument(format!(
                "{file} is a script of the game: its own object starts it. Leave the start \
                 settings out, or edit the LuaAudioScript object"
            )));
        }
        Some(start) => {
            let script = deploy::Script {
                chunk_name: &String::from_utf8_lossy(&chunk_name),
                start,
                chunk: &chunk.to_bytes(),
                text: Some(utf8()?),
            };
            let made = deploy::deploy_script(game, index, ws, stream, &script)?;
            (made.changed, Vec::new())
        }
        None => {
            let label = format!("Edit script {file}");
            let saved = save(game, ws, &target, text, &label)?;
            (saved.changed, saved.notes())
        }
    };
    Ok(Written {
        key,
        file,
        created: false,
        changed,
        notes,
        unknown,
    })
}

/// A name a new script can have: the chunk is `<name>.lua`.
pub fn check_name(name: &str) -> Result<()> {
    let plain = !name.is_empty()
        && name.len() <= 40
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    match plain {
        true => Ok(()),
        false => Err(Error::InvalidArgument(format!(
            "`{name}` cannot name a script: 1 to 40 letters, digits and `_`"
        ))),
    }
}

/// The text a new script starts with: what runs when it starts and stops,
/// and a listener of messages.
pub fn template(name: &str) -> String {
    format!(
        r#"-- {name}.lua
-- The game calls "startup" when the script starts and "shutdown" when it stops.

local SCRIPT = "{name}.lua"
local receiver

local function on_message(self, message, dtype, data)
  -- message: the name of the message that came
end

RegisterFunction(SCRIPT, "startup", function()
  receiver = NewMessageReceiver(on_message)
  -- receiver:AddMessage("my_message")
end)

RegisterFunction(SCRIPT, "shutdown", function()
  if receiver then
    receiver:Delete()
    receiver = nil
  end
end)
"#
    )
}
