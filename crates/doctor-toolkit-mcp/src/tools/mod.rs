//! The read-only tools. Each takes the toolkit and its parameters and
//! returns JSON (or text) that the server fences off as game data.
//!
//! The writing tools of stage 51 are in modules of their own ([`edit`],
//! [`build`], [`play`], the writes of [`live`]) behind routers of their own
//! that the flags of the server turn on.

pub mod assets;
pub mod balance;
pub mod build;
pub mod capture;
pub mod car;
pub(crate) mod confirmed;
pub mod create;
pub mod cutscene;
pub mod cutscene_make;
pub mod debug;
pub mod dialogue;
pub mod district;
pub mod document;
pub mod economy;
pub mod edit;
pub mod export;
pub mod files;
pub mod game;
pub mod import;
pub mod json;
pub mod kb;
pub mod level;
pub mod live;
pub mod logic;
pub mod logic_debug;
pub mod mission;
pub mod mods;
pub mod npc;
pub mod people;
pub mod place;
pub mod play;
pub mod project_ops;
pub mod quality;
pub mod release;
pub mod roads;
pub mod runs;
pub mod scene;
pub mod screens;
pub mod search;
pub mod show;
pub mod sounds;
pub mod types;
pub mod variants;
pub mod venue;
pub mod view;
pub mod wizards;
pub mod workspace;

use schemars::JsonSchema;
use serde::Deserialize;

use doctor_toolkit::navigation::{Query, RecordId, search as nav_search};
use doctor_toolkit::workspace::ResourceKey;

use crate::state::{ToolError, ToolResult, Toolkit, fail};

/// What a tool returns: JSON, or plain text (Lua source) with a JSON head.
pub enum Output {
    Json(serde_json::Value),
    Text(String),
    /// A picture (PNG) and what it shows.
    Image {
        png: Vec<u8>,
        info: serde_json::Value,
    },
}

// ------------------------------------------------------------ parameters

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct GameInfoParams {}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ListStreamsParams {
    /// Only streams whose name starts with this, e.g. `gf2/miami/local`.
    #[serde(default)]
    pub prefix: Option<String>,
    /// Skip this many streams (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many streams (default 200, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SearchParams {
    /// Search words: a part of a name (`wheel`, `"rear wheel"`), a glob
    /// (`car_*_lod?`), a hash (`0x9cf57f36`), a resource key, and filters
    /// `type:mesh,material`, `stream:mp_mall`, `kind:object`,
    /// `text:Don Corleone` (text of strings, rest of the line). A query of
    /// filters only (`type:dlg`) lists every such resource.
    pub query: String,
    /// Skip this many results (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many results (default 30, at most 200).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct GameTypesParams {
    /// A value list by key: family, city, venue, building_type, weapon,
    /// crew_specialty, sound_category, emotion. Gives its values with
    /// hashes, numbers, notes, source and confidence.
    #[serde(default, rename = "enum")]
    pub list: Option<String>,
    /// A message by name, or by hash as `0x` and eight hexadecimal digits:
    /// where the name comes from (engine, game, custom, unknown), who sends
    /// and hears it in the game files, its data, whether a new name collides
    /// with a game message.
    #[serde(default)]
    pub message: Option<String>,
    /// Messages of the game files whose name contains this text.
    #[serde(default)]
    pub search: Option<String>,
    /// A SimGroup class (name or eight hexadecimal digits of the hash): what
    /// its attributes mean (MsgIn, MsgOut, Ref<Class>, Res<type>,
    /// Enum<list>, Seconds, Money, Bool) with confidence.
    #[serde(default)]
    pub class: Option<String>,
    /// At most this many results of `search` (default 40, at most 200).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct KbSearchParams {
    /// Words to find (case-insensitive, every word must occur; a part of a
    /// word matches): `шина сообщений`, `0x00408A00`, `Gun`, `wgi`. The notes
    /// are written in Russian; names of classes, messages and functions are
    /// as in the game.
    #[serde(default)]
    pub query: Option<String>,
    /// Only notes of this type: map, index, engine, system, class, resource,
    /// message, exe, question, experiment, research.
    #[serde(default, rename = "type")]
    pub note_type: Option<String>,
    /// Only notes of this status: known, partial, hypothesis, unknown, planned.
    #[serde(default)]
    pub status: Option<String>,
    /// Skip this many results (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many results (default 20, at most 100).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct KbNoteParams {
    /// Path of the note below the knowledge base, as kb_search gives it:
    /// `engine/message-bus.md`, `classes/Gun.md`; `index.md` is the map.
    pub note: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ResourceParams {
    /// A resource key `stream:type:ids` (from `search`), or a search query
    /// with exactly one result.
    pub resource: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ResourceJsonParams {
    /// A resource key `stream:type:ids` (from `search`), or a search query
    /// with exactly one result.
    pub resource: String,
    /// Only this part of the JSON, as a JSON Pointer: `/objects/3`,
    /// `/strings/0`. Not for Lua scripts.
    #[serde(default)]
    pub pointer: Option<String>,
    /// Start at this character of the result (from `next_offset` of the previous call).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many characters (default 20000; capped by the server limit).
    #[serde(default)]
    pub max_chars: Option<usize>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LookupHashParams {
    /// A 32-bit hash: `0x9cf57f36`, `9cf57f36` (eight hex digits) or decimal.
    #[serde(default)]
    pub hash: Option<String>,
    /// A name to hash under every hash function of the engine (and look up
    /// where those hashes occur).
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct StringsParams {
    /// Text to find in the localised strings (case-insensitive).
    #[serde(default)]
    pub text: Option<String>,
    /// Or: the hash of a string entry (`0x…`), in every table and language.
    #[serde(default)]
    pub hash: Option<String>,
    /// Only this language column: its code when the table names it (`en`),
    /// else the column name — `text` (English), `text1`, `text2`, ... as
    /// results show them.
    #[serde(default)]
    pub language: Option<String>,
    /// Skip this many strings (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many strings (default 50, at most 300).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LogicGraphParams {
    /// Start object: `<stream>#<resource>:<object>` (as `level_objects`
    /// and `logic_graph` print ids), or an object name (`CMD_SetName`).
    #[serde(default)]
    pub object: Option<String>,
    /// Or: a message name — who sends it and who hears it across the game.
    #[serde(default)]
    pub message: Option<String>,
    /// Or: a scope for an overview — `mission:<name>`, `checkpoint:<n>`,
    /// `stream:<stream>`, `group:<stream>#<resource>`, `level:<stream>`, `game`.
    #[serde(default)]
    pub scope: Option<String>,
    /// With `object`: how many message hops to follow (default 1, at most 4).
    #[serde(default)]
    pub depth: Option<usize>,
    /// With `object`: `down` (messages it sends → listeners), `up` (senders
    /// of what it hears) or `both` (default).
    #[serde(default)]
    pub direction: Option<String>,
    /// Skip this many listed items (paging of `message` and `scope`).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many objects or messages (default 100, at most 400).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LevelObjectsParams {
    /// A stream with SimGroups (`gf2/miami/local/bonita/high/terrain06`) or
    /// a prefix of such streams (`gf2/miami/local/bonita`).
    pub stream: String,
    /// Only objects whose class or name contains this text.
    #[serde(default)]
    pub filter: Option<String>,
    /// Only objects within `radius` of this point `[x, y, z]` (Y is up), nearest first.
    #[serde(default)]
    pub near: Option<[f32; 3]>,
    /// Radius for `near` in metres (default 30).
    #[serde(default)]
    pub radius: Option<f32>,
    /// Skip this many objects (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many objects (default 100, at most 500).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Read the game files only, without the edits of the workspace.
    #[serde(default)]
    pub original: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct WorkspaceStatusParams {
    /// Skip this many changes (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many changes (default 100, at most 500).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct WorkspaceDiffParams {
    /// Only changes whose key contains this text (a stream, a type, an id).
    #[serde(default)]
    pub filter: Option<String>,
    /// Skip this many changes (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many changes (default 20, at most 100).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ProjectStatusParams {
    /// List unchanged entries too.
    #[serde(default)]
    pub all: Option<bool>,
    /// Skip this many entries (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// At most this many entries (default 100, at most 500).
    #[serde(default)]
    pub limit: Option<usize>,
}

// ------------------------------------------------------------ helpers

/// `value` or `default`, at most `max`.
pub fn clamp(value: Option<usize>, default: usize, max: usize) -> usize {
    value.unwrap_or(default).clamp(1, max)
}

/// A 32-bit hash: `0x…`, eight hex digits, or a decimal number.
pub fn parse_hash(text: &str) -> ToolResult<u32> {
    let t = text.trim();
    let hex = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"));
    let parsed = match hex {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None if t.len() == 8 && t.chars().all(|c| c.is_ascii_hexdigit()) => {
            u32::from_str_radix(t, 16).ok()
        }
        None => t.parse::<u32>().ok(),
    };
    parsed.ok_or_else(|| {
        ToolError(format!(
            "`{t}` is not a hash: write 0x9cf57f36, 9cf57f36 or a decimal number"
        ))
    })
}

pub fn hex(value: u32) -> String {
    format!("{value:08x}")
}

/// The record a key or a one-result query names.
pub fn resolve(kit: &Toolkit, text: &str) -> ToolResult<RecordId> {
    let index = kit.index();
    let text = text.trim();
    if let Ok(key) = text.parse::<ResourceKey>() {
        return index
            .find_key(&key)
            .ok_or_else(|| ToolError(format!("no resource {key} in the game index")));
    }
    let query = Query::parse(text)?;
    if query.is_empty() {
        return fail("give a resource key (`stream:type:ids`) or a search query");
    }
    let (results, total) = nav_search::search(index, &query, 10);
    match total {
        0 => fail(format!("nothing matches `{text}`; try `search`")),
        1 => Ok(results[0].record),
        n => {
            let keys: Vec<String> = results
                .iter()
                .map(|r| format!("{} ({})", index.key(r.record), index.label(r.record)))
                .collect();
            fail(format!(
                "`{text}` matches {n} resources; give one key. First ones: {}",
                keys.join("; ")
            ))
        }
    }
}

/// `key`, `label`, `type`, `stream`, `index` of a record.
pub fn brief(kit: &Toolkit, id: RecordId) -> serde_json::Value {
    let index = kit.index();
    let record = index.record(id);
    serde_json::json!({
        "key": index.key(id).to_string(),
        "label": index.label(id),
        "type": doctor_toolkit::resource::names::type_tags().display(record.header.type_id),
        "stream": index.stream_name(index.stream_of(id)),
        "index": record.resource,
    })
}

/// An object id as the tools print it: `<stream>#<resource>:<object>`.
pub fn object_id(kit: &Toolkit, group: doctor_toolkit::level::Location, object: usize) -> String {
    let stream = kit
        .game
        .streams()
        .get(group.stream)
        .map_or_else(|| format!("#{}", group.stream), |s| s.stream_name());
    format!("{stream}#{}:{object}", group.resource)
}

/// Parses `<stream>#<resource>:<object>`, or `<SimGroup key>:<object>` as
/// the tools name objects of a SimGroup the workspace added (when the
/// stream is one of `kit`'s: see [`Toolkit::with_new_streams`]).
pub fn parse_object_id(
    kit: &Toolkit,
    text: &str,
) -> ToolResult<Option<(doctor_toolkit::level::Location, usize)>> {
    let Some((group, object)) = text.trim().rsplit_once(':') else {
        return Ok(None);
    };
    if let Ok(key) = group.parse::<doctor_toolkit::workspace::ResourceKey>()
        && let Ok(object) = object.parse()
    {
        let stream = kit.stream(&key.stream)?;
        let resource = key
            .find_in(kit.game.open_stream(stream)?.layout())
            .ok_or_else(|| {
                ToolError(format!(
                    "{key} is not in the stream yet: a SimGroup added to a stream of the game \
                     can be wired after workspace_apply"
                ))
            })?;
        return Ok(Some((
            doctor_toolkit::level::Location { stream, resource },
            object,
        )));
    }
    let Some((stream, resource)) = group.rsplit_once('#') else {
        return Ok(None);
    };
    let object = object
        .parse()
        .map_err(|_| ToolError(format!("`{object}` is not an object number")))?;
    let resource = resource
        .parse()
        .map_err(|_| ToolError(format!("`{resource}` is not a resource number")))?;
    let stream = kit.stream(stream)?;
    Ok(Some((
        doctor_toolkit::level::Location { stream, resource },
        object,
    )))
}
