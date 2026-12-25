//! Screens, menus and the HUD of the game: its interface files (`apx`) as
//! movies that can be changed and added to.
//!
//! - [`movies`], [`find`]: the movies of the game and those the workspace
//!   adds;
//! - [`edit`]: a list of [`Edit`]s of one movie, one undoable operation;
//! - [`recipes`]: an item of the pause menu, an element of the HUD, a screen
//!   with a message that opens it;
//! - [`check`]: what is wrong with a movie;
//! - [`render`]: a picture of a frame.
//!
//! `docs/screens.md` says what the game does with all this.

pub mod check;
pub mod recipes;
pub mod render;
pub mod request;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use crate::game::{GameInstance, ResourceIndex};
use crate::hash::{sdbm, string_id};
use crate::level::edit::as_one;
use crate::resource::flash::ops::{Align, Edit, Pixels, colour_text};
use crate::resource::flash::{Character, Flash, ItemKind, Kind};
use crate::resource::lh2::StringTable;
use crate::text::{self, NewString};
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result};

const TYPE_APX: u32 = sdbm(b"apx");

/// The stream with the interface of the running game; the main menu before
/// it is in `gf2/frontend`.
pub const GAME_STREAM: &str = "gf2/globals_global";

/// Movies `godfather2.exe` holds inside itself and takes from there: their
/// files in the streams are not read. From the code (`0x005BE670`), not
/// confirmed by a changed file in the game.
pub const MOVIES_OF_THE_PROGRAM: [&str; 11] = [
    "communitymenu",
    "controlsetup",
    "doncontrol",
    "finalscore",
    "frontendoptions",
    "hudmultiplayer",
    "moneypopup",
    "onlineinstruct",
    "onlinemenu",
    "scoreboard",
    "systemsettings",
];

/// Where a movie is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieAt {
    /// A resource of a game stream.
    Game { stream: usize, resource: usize },
    /// A resource the workspace adds, by its key.
    Added,
}

/// An interface file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movie {
    /// Name other movies and the program call it by.
    pub title: String,
    pub key: ResourceKey,
    pub at: MovieAt,
    /// The workspace changes or adds it.
    pub changed: bool,
}

impl Movie {
    pub fn to_json(&self) -> Value {
        json!({
            "title": self.title,
            "stream": self.key.stream,
            "resource": match self.at {
                MovieAt::Game { resource, .. } => Some(resource),
                MovieAt::Added => None,
            },
            "key": self.key.to_string(),
            "added": self.at == MovieAt::Added,
            "changed": self.changed,
            "in_program": self.in_program(),
        })
    }

    /// Whether the game has this movie inside its program
    /// ([`MOVIES_OF_THE_PROGRAM`]).
    pub fn in_program(&self) -> bool {
        MOVIES_OF_THE_PROGRAM.contains(&self.title.to_lowercase().as_str())
    }

    /// Its data as the workspace has them.
    pub fn data(&self, game: &GameInstance, ws: &Workspace) -> Result<Vec<u8>> {
        match self.at {
            MovieAt::Game { stream, resource } => ws.current_data(game, stream, resource),
            MovieAt::Added => ws.data(&self.key)?.ok_or_else(|| {
                Error::InvalidArgument(format!("{} is not in the workspace", self.key))
            }),
        }
    }

    pub fn open(&self, game: &GameInstance, ws: &Workspace) -> Result<Flash> {
        Flash::parse(&self.data(game, ws)?)
    }

    /// Records new data as one undoable operation; whether anything changed.
    fn record(
        &self,
        game: &GameInstance,
        ws: &mut Workspace,
        data: Vec<u8>,
        label: &str,
    ) -> Result<bool> {
        match self.at {
            MovieAt::Game { stream, resource } => {
                ws.set_resource(game, stream, resource, data, label)
            }
            MovieAt::Added => Ok(ws
                .change_resources_and_added(
                    game,
                    label,
                    &[],
                    &[],
                    &[(self.key.clone(), Some(data))],
                )?
                .is_some()),
        }
    }
}

/// Every interface file, also those the workspace adds; without those it
/// removes and those that cannot be read.
pub fn movies(game: &GameInstance, ws: &Workspace, index: &ResourceIndex) -> Vec<Movie> {
    let mut out = Vec::new();
    let title = |data: &[u8]| {
        let title = crate::resource::apx::AptFile::parse(data).ok()?.title()?;
        (!title.is_empty()).then_some(title)
    };
    for e in (index.entries.iter()).filter(|e| e.header.type_id == TYPE_APX) {
        let (stream, resource) = (e.stream as usize, e.resource as usize);
        let key = ResourceKey::new(&game.streams()[stream].stream_name(), &e.header);
        let change = ws.change(&key);
        if change.is_some_and(|c| c.removed) {
            continue;
        }
        let Some(title) = (ws.current_data(game, stream, resource).ok()).and_then(|d| title(&d))
        else {
            continue;
        };
        out.push(Movie {
            title,
            changed: change.is_some(),
            key,
            at: MovieAt::Game { stream, resource },
        });
    }
    for change in ws.changes() {
        // One that is applied is in the index too.
        if change.key.type_id != TYPE_APX
            || !change.is_added()
            || out.iter().any(|m| m.key == change.key)
        {
            continue;
        }
        if let Some(title) = (ws.data(&change.key).ok().flatten()).and_then(|d| title(&d)) {
            out.push(Movie {
                title,
                key: change.key.clone(),
                at: MovieAt::Added,
                changed: true,
            });
        }
    }
    for movie in &mut out {
        if ws.change(&movie.key).is_some_and(|c| c.is_added()) {
            movie.at = MovieAt::Added;
        }
    }
    out.sort_by(|a, b| (&a.title, &a.key.stream).cmp(&(&b.title, &b.key.stream)));
    out
}

/// The movie called `title`. Several streams have movies of one title: without
/// `stream` the one of the running game ([`GAME_STREAM`]) is taken.
pub fn find(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    stream: Option<&str>,
    title: &str,
) -> Result<Movie> {
    let all = movies(game, ws, index);
    let stream = stream.map(crate::workspace::key::normalize_stream);
    let mut found: Vec<&Movie> = (all.iter())
        .filter(|m| m.title.eq_ignore_ascii_case(title.trim()))
        .filter(|m| stream.as_ref().is_none_or(|s| *s == m.key.stream))
        .collect();
    if found.len() > 1
        && let Some(at) = found.iter().position(|m| m.key.stream == GAME_STREAM)
    {
        found = vec![found[at]];
    }
    match found.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(Error::InvalidArgument(format!(
            "there is no movie `{title}`{}; `screens list` shows them",
            stream.map_or_else(String::new, |s| format!(" in {s}"))
        ))),
        many => Err(Error::InvalidArgument(format!(
            "`{title}` is in several streams, name one: {}",
            (many.iter())
                .map(|m| m.key.stream.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// What an edit did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Done {
    /// Label of the operation; `None` when nothing changed.
    pub operation: Option<String>,
    /// Movies it changed or added.
    pub movies: Vec<String>,
    /// What to know about the result.
    pub notes: Vec<String>,
}

/// Reads the picture files the edits name; relative names start at `dir`.
fn read_picture(dir: Option<&Path>, name: &str) -> Result<Pixels> {
    let path = match dir {
        Some(dir) => dir.join(name),
        None => Path::new(name).to_owned(),
    };
    if !path.is_absolute() {
        return Err(Error::InvalidArgument(format!(
            "`{name}`: give the whole path of the picture"
        )));
    }
    Pixels::from_png(&std::fs::read(&path).map_err(|e| Error::io(&path, e))?)
}

/// Makes `edits` in `movie`: all of them, as one undoable operation, or none.
/// Relative names of pictures start at `dir`.
pub fn edit(
    game: &GameInstance,
    ws: &mut Workspace,
    movie: &Movie,
    edits: &[Edit],
    dir: Option<&Path>,
) -> Result<Done> {
    let label = match edits {
        [] => return Err(Error::InvalidArgument("there are no edits".into())),
        [one] => format!("{} in the movie {}", describe_edit(one), movie.title),
        many => format!("{} edits of the movie {}", many.len(), movie.title),
    };
    let mut flash = movie.open(game, ws)?;
    for (number, edit) in edits.iter().enumerate() {
        flash
            .apply(edit, &mut |name| read_picture(dir, name))
            .map_err(|e| match edits.len() {
                1 => e,
                _ => Error::InvalidArgument(format!("edit {}: {e}", number + 1)),
            })?;
    }
    let data = finish(&flash)?;
    let changed = movie.record(game, ws, data, &label)?;
    Ok(Done {
        operation: changed.then_some(label),
        movies: vec![movie.title.clone()],
        notes: notes(movie),
    })
}

fn notes(movie: &Movie) -> Vec<String> {
    let mut out = Vec::new();
    if movie.in_program() {
        out.push(format!(
            "the game seems to take `{}` from its program, not from this file: \
             the change may not show",
            movie.title
        ));
    }
    out
}

/// The bytes of a changed movie, read once more the way the game does.
fn finish(flash: &Flash) -> Result<Vec<u8>> {
    let bytes = flash.to_bytes()?;
    Flash::parse(&bytes)?.verify()?;
    Ok(bytes)
}

fn describe_edit(edit: &Edit) -> String {
    match edit {
        Edit::Clip { export, .. } if export.is_empty() => "Add a clip".into(),
        Edit::Clip { export, .. } => format!("Add the clip {export}"),
        Edit::Text { text, .. } => format!("Add the text {text:?}"),
        Edit::Picture { .. } => "Add a picture".into(),
        Edit::Box { .. } => "Add a box".into(),
        Edit::Place { what, .. } => format!("Place {what}"),
        Edit::Move { what, .. } => format!("Move {what}"),
        Edit::Remove { what, .. } => format!("Remove {what}"),
        Edit::SetText { what, .. } => format!("Change the text field {what}"),
        Edit::Frames { clip, add } => format!("Add {add} frame(s) to {clip}"),
        Edit::Label { name, .. } => format!("Name a frame {name}"),
        Edit::Script { clip, .. } => format!("Add a script to {clip}"),
        Edit::ReplaceScript { clip, .. } => format!("Replace a script of {clip}"),
    }
}

/// A text field in the texts of every language: the string table entry `name`
/// gets the texts (it is added when no table has it) and the field shows it.
/// One undoable operation.
#[allow(clippy::too_many_arguments)]
pub fn set_words(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    movie: &Movie,
    what: &str,
    name: &str,
    words: &BTreeMap<String, String>,
) -> Result<Done> {
    let label = format!("Change the words of {what} in the movie {}", movie.title);
    let first = (words.values().next())
        .ok_or_else(|| Error::InvalidArgument("there are no texts".into()))?;
    let since = ws.head();
    as_one(
        ws,
        |ws| {
            let known = !words_of(game, ws, index, name)?.is_empty();
            if known {
                for (language, text) in words {
                    change_word(game, ws, index, name, language, text)?;
                }
            } else {
                let english = words
                    .iter()
                    .find(|(l, _)| l.eq_ignore_ascii_case("en") || l.eq_ignore_ascii_case("us"));
                let new = NewString {
                    name: name.to_owned(),
                    text: english.map_or(first, |(_, t)| t).clone(),
                    translations: words.clone(),
                };
                let tables = text::language_tables(game, index)?;
                text::plan_add(game, ws, index, &tables, &new)?.commit(ws, game)?;
            }
            let shown = format!("${name}");
            let flash = movie.open(game, ws)?;
            let id = flash.resolve_any(&what.into())?;
            let now = flash
                .characters()?
                .into_iter()
                .flatten()
                .find(|c| c.id == id);
            match now.map(|c| c.kind) {
                Some(Kind::Text(t)) if t.text == shown => {}
                Some(Kind::Text(_)) => {
                    let field = Edit::SetText {
                        what: what.to_owned(),
                        text: Some(shown),
                        size: None,
                        font: None,
                        height: None,
                        colour: None,
                        align: None,
                        wrap: None,
                    };
                    edit(game, ws, movie, &[field], None)?;
                }
                _ => {
                    return Err(Error::InvalidArgument(format!(
                        "`{what}` is not a text field"
                    )));
                }
            }
            Ok(Done {
                operation: (ws.head() > since).then(|| label.clone()),
                movies: vec![movie.title.clone()],
                notes: notes(movie),
            })
        },
        |_| label.clone(),
    )
}

/// Gives string `name` a new text in the tables of one language.
fn change_word(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    name: &str,
    language: &str,
    text: &str,
) -> Result<()> {
    let mut known = Vec::new();
    let mut found = false;
    for table in text::language_tables(game, index)? {
        let data = StringTable::parse(&ws.current_data(game, table.stream, table.resource)?)?;
        // A table of one language has no name of its own for the column.
        let own = data.languages.is_empty();
        let codes = match own {
            true => table.language.iter().cloned().collect(),
            false => data.languages.clone(),
        };
        if codes.iter().any(|c| c.eq_ignore_ascii_case(language)) {
            let edit = text::StringEdit {
                hash: string_id(name),
                text: text.to_owned(),
                language: (!own).then(|| language.to_owned()),
            };
            text::plan_edits(game, ws, &[table], &[edit])?.commit(ws, game)?;
            found = true;
        }
        known.extend(codes);
    }
    match found {
        true => Ok(()),
        false => Err(Error::InvalidArgument(format!(
            "the game has no language `{language}`; it has {}",
            known.join(", ")
        ))),
    }
}

/// The texts of string `name` by language, from the string tables of the
/// languages; empty when none has it.
pub fn words_of(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    name: &str,
) -> Result<BTreeMap<String, String>> {
    let hash = string_id(name.trim_start_matches('$'));
    let mut out = BTreeMap::new();
    for table in text::language_tables(game, index).unwrap_or_default() {
        let data = StringTable::parse(&ws.current_data(game, table.stream, table.resource)?)?;
        let Some(at) = data.find(hash) else { continue };
        for (column, texts) in data.strings.iter().enumerate() {
            let language = (data.languages.get(column).cloned())
                .or_else(|| table.language.clone())
                .unwrap_or_else(|| format!("#{column}"));
            if let Some(text) = texts.get(at) {
                out.insert(language, text.clone());
            }
        }
    }
    Ok(out)
}

/// The texts of one language: what `$name` shows.
#[derive(Debug, Clone, Default)]
pub struct Words(std::collections::HashMap<u32, String>);

impl Words {
    /// The texts of every language of the game with its code, in the order of
    /// its list of languages.
    pub fn all(game: &GameInstance, ws: &Workspace, index: &ResourceIndex) -> Vec<(String, Self)> {
        let mut out: Vec<(String, Self)> = Vec::new();
        for table in text::language_tables(game, index).unwrap_or_default() {
            let Some(data) = (ws.current_data(game, table.stream, table.resource).ok())
                .and_then(|d| StringTable::parse(&d).ok())
            else {
                continue;
            };
            for (column, texts) in data.strings.iter().enumerate() {
                let Some(language) = data.languages.get(column).or(table.language.as_ref()) else {
                    continue;
                };
                let at = match out.iter().position(|(l, _)| l == language) {
                    Some(at) => at,
                    None => {
                        out.push((language.clone(), Self::default()));
                        out.len() - 1
                    }
                };
                for (hash, text) in data.hashes.iter().zip(texts) {
                    (out[at].1.0.entry(*hash)).or_insert_with(|| text.clone());
                }
            }
        }
        out
    }

    /// Those of `language`; of the first one when `None`.
    pub fn read(
        game: &GameInstance,
        ws: &Workspace,
        index: &ResourceIndex,
        language: Option<&str>,
    ) -> Self {
        (Self::all(game, ws, index).into_iter())
            .find(|(code, _)| language.is_none_or(|l| l.eq_ignore_ascii_case(code)))
            .map(|(_, words)| words)
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What `text` of a field shows: the string of a `$name`, else itself.
    pub fn show(&self, text: &str) -> String {
        if let Some(name) = text.strip_prefix('$') {
            return (self.0.get(&string_id(name)).cloned()).unwrap_or_else(|| text.to_owned());
        }
        text.to_owned()
    }

    /// The text of the string `name`, with or without its `$`.
    pub fn get(&self, name: &str) -> Option<&str> {
        let hash = string_id(name.trim_start_matches('$'));
        self.0.get(&hash).map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.0
            .contains_key(&string_id(name.trim_start_matches('$')))
    }
}

/// A movie as data: its clips with their frames, texts, pictures, exports,
/// imports; scripts as text with `scripts`.
pub fn describe(flash: &Flash, scripts: bool) -> Result<Value> {
    let characters = flash.characters()?;
    let exports = flash.exports()?;
    let name_of = |id: u32| {
        (exports.iter().find(|e| e.character == id)).map(|e| Value::from(e.name.as_str()))
    };
    let mut listed = Vec::new();
    for character in characters.iter().flatten() {
        listed.push(describe_character(
            flash,
            character,
            name_of(character.id),
            scripts,
        )?);
    }
    let (width, height) = flash.size()?;
    Ok(json!({
        "title": flash.title(),
        "size": [width, height],
        "frame_ms": flash.frame_time()?,
        "exports": exports.iter().map(|e| json!({"name": e.name, "character": e.character})).collect::<Vec<_>>(),
        "imports": flash.imports()?.iter().map(|i| json!({"movie": i.movie, "name": i.name, "character": i.character})).collect::<Vec<_>>(),
        "textures": flash.file.textures().map(|t| t.len()).unwrap_or(0),
        "edits": flash.journal(),
        "characters": listed,
    }))
}

fn describe_character(
    flash: &Flash,
    character: &Character,
    export: Option<Value>,
    scripts: bool,
) -> Result<Value> {
    let id = character.id;
    let mut out = match &character.kind {
        Kind::Shape { bounds, geometry } => {
            let meshes = flash.geometry(*geometry)?;
            let pictures: Vec<u32> = meshes.iter().filter_map(|m| m.texture).collect();
            json!({"kind": "shape", "bounds": bounds, "pictures": pictures})
        }
        Kind::Text(t) => json!({
            "kind": "text", "bounds": t.bounds, "text": t.text, "variable": t.variable,
            "font": t.font, "height": t.height, "colour": colour_text(t.colour),
            "align": Align::from_number(t.align), "wrap": t.wrap,
        }),
        Kind::Font { name } => json!({"kind": "font", "name": name}),
        Kind::Image { id } => json!({"kind": "image", "texture": id}),
        Kind::Imported { movie, name } => {
            json!({"kind": "imported", "movie": movie, "name": name})
        }
        Kind::Clip { frames } | Kind::Movie { frames } => {
            let mut list = Vec::new();
            for (number, frame) in frames.iter().enumerate() {
                let mut items = Vec::new();
                for item in &frame.items {
                    items.push(match &item.kind {
                        ItemKind::Script { code } => script_json(flash, *code, scripts)?,
                        ItemKind::Prepare { character, code } => {
                            let mut v = script_json(flash, *code, scripts)?;
                            v["prepares"] = (*character).into();
                            v
                        }
                        ItemKind::Label { name } => json!({"label": name}),
                        ItemKind::Remove { depth } => json!({"remove": depth}),
                        ItemKind::Background { colour } => {
                            json!({"background": colour_text(*colour)})
                        }
                        ItemKind::Place(p) => {
                            use crate::resource::flash::place;
                            let mut v = json!({"depth": p.depth});
                            if let Some(c) = p.character {
                                v["place"] = c.into();
                            }
                            if !p.name.is_empty() {
                                v["name"] = p.name.clone().into();
                            }
                            if p.flags & place::MATRIX != 0 {
                                v["matrix"] = json!(p.matrix);
                            }
                            if p.flags & place::COLOUR != 0 {
                                v["tint"] = colour_text(p.tint).into();
                            }
                            if p.flags & place::MOVE != 0 {
                                v["changes"] = true.into();
                            }
                            let mut events = Vec::new();
                            for (event, _, code) in &p.events {
                                let mut e = script_json(flash, *code, scripts)?;
                                e["event"] = (*event).into();
                                events.push(e);
                            }
                            if !events.is_empty() {
                                v["events"] = events.into();
                            }
                            v
                        }
                    });
                }
                if !items.is_empty() {
                    list.push(json!({"frame": number + 1, "items": items}));
                }
            }
            json!({"kind": "clip", "frame_count": frames.len(), "frames": list})
        }
    };
    out["character"] = id.into();
    if let Some(export) = export {
        out["export"] = export;
    }
    Ok(out)
}

fn script_json(flash: &Flash, code: usize, whole: bool) -> Result<Value> {
    if !whole {
        return Ok(json!({"script": true}));
    }
    let text = flash.script_text(code)?;
    let mut v = json!({"script": text.text});
    if !text.whole {
        v["reference_only"] = true.into();
    }
    Ok(v)
}
